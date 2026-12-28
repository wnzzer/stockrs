use anyhow::{anyhow, ensure, Context, Result};
use async_trait::async_trait;
use serde_json::Value;

use super::source::{http_client, KlineSource, QuoteSource};
use super::{KLine, Market, Period, Quote};
use crate::utils::date::{dash_date, quote_time};

pub struct Tencent;

fn prefix(m: Market) -> &'static str {
    match m {
        Market::SH => "sh",
        Market::SZ => "sz",
        Market::HK => "hk",
        Market::US => "us",
    }
}

async fn quote_text(list: &str) -> Result<String> {
    let bytes = http_client()?
        .get(format!("https://qt.gtimg.cn/q={list}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    Ok(encoding_rs::GBK.decode(&bytes).0.into_owned())
}

fn record(line: &str) -> Option<(&str, &str)> {
    let (symbol, rest) = line.trim().strip_prefix("v_")?.split_once('=')?;
    let (_, quoted) = rest.split_once('"')?;
    Some((symbol, quoted.rsplit_once('"')?.0))
}

/// 美股行情只需 usAAPL，日线必须用行情第 2 栏的 AAPL.OQ / BRK.B.N / SPY.AM。
/// 只拆最后一个点，以免把类别股 BRK.B 截断为 BRK。
fn us_kline_symbol(code: &str, text: &str) -> Option<String> {
    let expected = format!("us{code}");
    let (_, inner) = text
        .lines()
        .filter_map(record)
        .find(|(s, _)| *s == expected)?;
    let full = inner.split('~').nth(2)?;
    let (base, venue) = full.rsplit_once('.')?;
    (base == code && !venue.is_empty() && venue.bytes().all(|b| b.is_ascii_uppercase()))
        .then(|| format!("us{full}"))
}

fn as_of(value: &str) -> Option<String> {
    if value.len() == 14 && value.bytes().all(|b| b.is_ascii_digit()) {
        let time = format!("{}:{}", &value[8..10], &value[10..12]);
        quote_time(&dash_date(&value[..8]), &time)
    } else {
        let (day, time) = value.split_once(' ')?;
        quote_time(day, time)
    }
}

/// 第 37 栏沪深为万元，港美股为原币。美股第 46 栏是英文名，PB 在 51。
fn parse_line(line: &str) -> Option<Quote> {
    let (sym, inner) = record(line)?;
    let market = Market::from_str(&sym.get(..2)?.to_ascii_uppercase())?;
    let code = &sym[2..];
    let f: Vec<_> = inner.split('~').collect();
    let num = |i: usize| f.get(i)?.parse::<f64>().ok().filter(|v| v.is_finite());
    let g = |i| num(i).unwrap_or(0.0);
    let price = num(3).filter(|v| *v > 0.0)?;
    let prev_close = g(4);
    let change = price - prev_close;
    let val = |i| num(i).filter(|v| *v != 0.0);
    let (pe, pb) = match market {
        Market::SH | Market::SZ => (val(39), val(46)),
        Market::HK => (val(57), val(58)),
        Market::US => (val(39), val(51)),
    };
    Some(Quote {
        market,
        as_of: f.get(30).and_then(|s| as_of(s)),
        code: code.to_string(),
        name: f[1].to_string(),
        price,
        prev_close,
        open: g(5),
        high: num(33).unwrap_or(price),
        low: num(34).unwrap_or(price),
        change,
        change_pct: if prev_close > 0.0 {
            change / prev_close
        } else {
            0.0
        },
        volume: g(6),
        amount: match market {
            Market::SH | Market::SZ => g(37) * 10000.0,
            Market::HK | Market::US => g(37),
        },
        turnover: num(38),
        pe,
        pb,
    })
}

#[async_trait]
impl QuoteSource for Tencent {
    fn name(&self) -> &'static str {
        "tencent"
    }

    async fn quote(&self, code: &str, market: Market) -> Result<Quote> {
        self.quotes(&[(code.to_string(), market)])
            .await?
            .pop()
            .ok_or_else(|| anyhow!("腾讯行情无数据，代码 {} 可能不存在", code))
    }

    async fn quotes(&self, reqs: &[(String, Market)]) -> Result<Vec<Quote>> {
        if reqs.is_empty() {
            return Ok(Vec::new());
        }
        let list = reqs
            .iter()
            .map(|(c, m)| format!("{}{c}", prefix(*m)))
            .collect::<Vec<_>>()
            .join(",");
        Ok(quote_text(&list)
            .await?
            .lines()
            .filter_map(parse_line)
            .collect())
    }
}

#[async_trait]
impl KlineSource for Tencent {
    fn name(&self) -> &'static str {
        "tencent"
    }

    async fn klines(
        &self,
        code: &str,
        market: Market,
        period: Period,
        beg: &str,
        end: &str,
    ) -> Result<(String, Vec<KLine>)> {
        ensure!(
            !period.is_intraday(),
            "腾讯源暂不支持分钟线({})",
            period.label()
        );
        let mut sym = format!("{}{code}", prefix(market));
        let (endpoint, count) = if market == Market::US {
            if !code.starts_with('.') {
                sym = us_kline_symbol(code, &quote_text(&sym).await?)
                    .ok_or_else(|| anyhow!("腾讯无法确定 {code} 所在交易所"))?;
            }
            ("usfqkline", 1000)
        } else {
            ("fqkline", 640)
        };
        let (beg, end) = (dash_date(beg), dash_date(end));
        let param = format!("{sym},day,{beg},{end},{count},qfq");
        let url = format!("https://web.ifzq.gtimg.cn/appstock/app/{endpoint}/get");
        let json: Value = http_client()?
            .get(url)
            .query(&[("param", param)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .context("解析腾讯K线响应失败")?;
        parse_klines(&json, &sym, code, &beg, &end)
    }
}

fn parse_klines(
    json: &Value,
    sym: &str,
    code: &str,
    beg: &str,
    end: &str,
) -> Result<(String, Vec<KLine>)> {
    let node = &json["data"][sym];
    let arr = node
        .get("qfqday")
        .or_else(|| node.get("day"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("腾讯K线缺少日K字段，代码 {code}"))?;
    let name = node["qt"][sym][1].as_str().unwrap_or_default().to_string();
    // usfqkline 实测忽略起始日期，增量更新要自行裁剪。
    let bars = arr
        .iter()
        .filter_map(|row| {
            let date = row[0].as_str()?;
            if date.len() != 10
                || (!beg.is_empty() && date < beg)
                || (!end.is_empty() && date > end)
            {
                return None;
            }
            let n = |i: usize| {
                row[i]
                    .as_str()?
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
            };
            Some(KLine {
                code: code.to_string(),
                date: date.to_string(),
                open: n(1)?,
                close: n(2)?,
                high: n(3)?,
                low: n(4)?,
                volume: n(5).unwrap_or_default(),
                amount: n(8).unwrap_or_default(),
                turnover: n(7),
            })
        })
        .collect();
    Ok((name, bars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_venue_and_share_class() {
        for (ticker, full) in [("AAPL", "AAPL.OQ"), ("BRK.B", "BRK.B.N"), ("SPY", "SPY.AM")] {
            let line = format!(r#"v_us{ticker}="200~名称~{full}~345.67~342.43~343.58~12929927";"#);
            assert_eq!(us_kline_symbol(ticker, &line), Some(format!("us{full}")));
            let q = parse_line(&line).unwrap();
            assert_eq!(q.market, Market::US);
            assert_eq!(q.code, ticker);
            assert_eq!(q.volume, 12929927.0);
            assert!(q.pb.is_none());
        }
        assert!(us_kline_symbol("V", r#"v_usV="200~错~OTHER.N";"#).is_none());
        assert!(parse_line(r#"v_usV="200~V~V.N~NaN";"#).is_none());
    }

    #[test]
    fn us_quote_layout_and_currency() {
        let mut f = vec![""; 52];
        f[3] = "98";
        f[4] = "100";
        f[30] = "2026-12-24 13:00:01";
        f[37] = "321";
        f[39] = "-9";
        f[46] = "Apple Inc.";
        f[51] = "12.5";
        let line = format!(r#"v_usAAPL="{}";"#, f.join("~"));
        let q = parse_line(&line).unwrap();
        assert_eq!(q.as_of.as_deref(), Some("2026-12-24 13:00"));
        assert_eq!(as_of("20261228154707").as_deref(), Some("2026-12-28 15:47"));
        assert_eq!(
            (q.pe, q.pb, q.amount, q.change_pct),
            (Some(-9.0), Some(12.5), 321.0, -0.02)
        );
    }

    #[test]
    fn daily_range_is_inclusive_even_when_provider_ignores_begin() {
        let j = serde_json::json!({"data":{"usBRK.B.N":{"qfqday":[
            ["2025-01-02","1","2","3","1","42"],["2025-01-03","2","3","4","1","52"],
            ["2025-01-06","1","2","3","1","99"]
        ]}}});
        let (_, k) = parse_klines(&j, "usBRK.B.N", "BRK.B", "2025-01-03", "2025-01-03").unwrap();
        assert_eq!(k.len(), 1);
        assert_eq!(
            (k[0].code.as_str(), k[0].close, k[0].volume),
            ("BRK.B", 3.0, 52.0)
        );
    }
}
