use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::Value;

use super::source::{http_client, KlineSource, QuoteSource};
use super::{KLine, Market, Period, Quote};

pub struct Sina;

use crate::utils::date::{dash_date, quote_time};

fn symbol(code: &str, market: Market) -> String {
    match market {
        Market::SH => format!("sh{code}"),
        Market::SZ => format!("sz{code}"),
        Market::HK => format!("rt_hk{code}"),
        Market::US => format!("gb_{}", code.to_ascii_lowercase().replace('.', "$")),
    }
}

/// [24] 是盘前盘后时刻，[25] 才是常规报价，例如 "Dec 24 01:00PM EST"。
fn us_time(year: &str, value: &str) -> Option<String> {
    let mut parts = value.split_ascii_whitespace();
    let mon = parts.next()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|&s| s == mon)?
        + 1;
    let day = parts.next()?.parse::<u32>().ok()?;
    let t = parts.next()?;
    let (h, m) = t.get(..5)?.split_once(':')?;
    let hour = match (h.parse::<u32>().ok()?, t.get(5..)?) {
        (h @ 1..=12, "AM") => h % 12,
        (h @ 1..=12, "PM") => h % 12 + 12,
        _ => return None,
    };
    quote_time(
        &format!("{year}-{month:02}-{day:02}"),
        &format!("{hour:02}:{m}"),
    )
}

fn parse_line(sym: &str, inner: &str) -> Option<Quote> {
    let (market, code) = if let Some(us) = sym.strip_prefix("gb_") {
        (Market::US, us.to_ascii_uppercase().replace('$', "."))
    } else if let Some(hk) = sym.strip_prefix("rt_hk") {
        (Market::HK, hk.to_string())
    } else {
        let market = match sym.get(..2)? {
            "sh" => Market::SH,
            "sz" => Market::SZ,
            _ => return None,
        };
        (market, sym[2..].to_string())
    };
    let f: Vec<_> = inner.split(',').collect();
    let num = |i: usize| f.get(i)?.parse::<f64>().ok().filter(|v| v.is_finite());
    let g = |i| num(i).unwrap_or(0.0);
    // 美股常规报价 [1]，盘前盘后报价 [21] 不参与计算。
    let [name, last, prev, open, high, low, vol, amount] = match market {
        Market::US => [0, 1, 26, 5, 6, 7, 10, 30],
        Market::HK => [1, 6, 3, 2, 4, 5, 12, 11],
        Market::SH | Market::SZ => [0, 3, 2, 1, 4, 5, 8, 9],
    };
    let price = num(last).filter(|v| *v > 0.0)?;
    let prev_close = num(prev)?;
    let change = price - prev_close;
    let as_of = match market {
        Market::US => f.get(29).zip(f.get(25)).and_then(|(y, t)| us_time(y, t)),
        Market::HK => f.get(17).zip(f.get(18)).and_then(|(d, t)| quote_time(d, t)),
        Market::SH | Market::SZ => f.get(30).zip(f.get(31)).and_then(|(d, t)| quote_time(d, t)),
    };
    let pe = match market {
        // 类别股在此字段可能给出另一类别的每股收益，不能用作该股的 PE。
        Market::US if !code.contains('.') => num(14),
        Market::HK => num(13),
        _ => None,
    };
    Some(Quote {
        market,
        as_of,
        code,
        name: f.get(name)?.to_string(),
        price,
        prev_close,
        open: g(open),
        high: g(high),
        low: g(low),
        change,
        change_pct: if prev_close > 0.0 {
            change / prev_close
        } else {
            0.0
        },
        volume: match market {
            Market::SH | Market::SZ => g(vol) / 100.0,
            Market::HK | Market::US => g(vol),
        },
        amount: g(amount),
        turnover: None,
        pe: pe.filter(|v| *v != 0.0),
        pb: None,
    })
}

#[async_trait]
impl QuoteSource for Sina {
    fn name(&self) -> &'static str {
        "sina"
    }

    async fn quote(&self, code: &str, market: Market) -> Result<Quote> {
        let mut v = self.quotes(&[(code.to_string(), market)]).await?;
        v.pop()
            .ok_or_else(|| anyhow!("新浪行情无数据，代码 {} 可能停牌或不存在", code))
    }

    /// 新浪 hq.sinajs.cn 原生支持一次查多只：list=sh600519,sz000858。需带 Referer，GBK 编码。
    async fn quotes(&self, reqs: &[(String, Market)]) -> Result<Vec<Quote>> {
        if reqs.is_empty() {
            return Ok(Vec::new());
        }
        let list = reqs
            .iter()
            .map(|(c, m)| symbol(c, *m))
            .collect::<Vec<_>>()
            .join(",");
        let bytes = http_client()?
            .get(format!("https://hq.sinajs.cn/list={list}"))
            .header("Referer", "https://finance.sina.com.cn")
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let (text, _, _) = encoding_rs::GBK.decode(&bytes);

        let mut out = Vec::new();
        for line in text.lines() {
            // var hq_str_sh600519="名称,...";
            let Some(sym) = line
                .split_once("hq_str_")
                .and_then(|(_, r)| r.split_once('=').map(|(l, _)| l))
            else {
                continue;
            };
            let Some(inner) = line
                .split_once('"')
                .and_then(|(_, r)| r.rsplit_once('"').map(|(l, _)| l))
            else {
                continue;
            };
            if let Some(q) = parse_line(sym, inner) {
                out.push(q);
            }
        }
        Ok(out)
    }
}

#[async_trait]
impl KlineSource for Sina {
    fn name(&self) -> &'static str {
        "sina"
    }

    /// 新浪K线（非前复权），仅返回最近约 1023 条，本地按区间过滤。
    /// 分钟线同一接口换 scale;date 字段变为 "YYYY-MM-DD HH:MM:SS",过滤取日期前缀。
    async fn klines(
        &self,
        code: &str,
        market: Market,
        period: Period,
        beg: &str,
        end: &str,
    ) -> Result<(String, Vec<KLine>)> {
        anyhow::ensure!(
            matches!(market, Market::SH | Market::SZ),
            "新浪K线仅支持沪深"
        );
        let sym = symbol(code, market);
        let url =
            "https://money.finance.sina.com.cn/quotes_service/api/json_v2.php/CN_MarketData.getKLineData";
        let resp = http_client()?
            .get(url)
            .query(&[
                ("symbol", sym.as_str()),
                ("scale", period.sina_scale()),
                ("ma", "no"),
                ("datalen", "1023"),
            ])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;

        let json: Value = serde_json::from_str(&resp).context("解析新浪K线响应失败")?;
        let arr = json
            .as_array()
            .ok_or_else(|| anyhow!("新浪K线返回异常，代码 {} 可能不存在", code))?;

        let beg_d = dash_date(beg);
        let end_d = dash_date(end);
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let day = item.get("day").and_then(Value::as_str).unwrap_or("");
            if day.is_empty() {
                continue;
            }
            // 分钟线 day 形如 "2025-01-15 14:00:00",区间过滤只比日期前缀。
            let day_date = &day[..day.len().min(10)];
            if !beg_d.is_empty() && day_date < beg_d.as_str() {
                continue;
            }
            if !end_d.is_empty() && day_date > end_d.as_str() {
                continue;
            }
            let n = |k: &str| {
                item.get(k)
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            out.push(KLine {
                code: code.to_string(),
                date: day.to_string(),
                open: n("open"),
                close: n("close"),
                high: n("high"),
                low: n("low"),
                volume: n("volume") / 100.0, // 股 -> 手
                amount: 0.0,
                turnover: None,
            });
        }
        Ok((String::new(), out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_us_and_hk_fields() {
        let s = symbol("BRK.B", Market::US);
        assert_eq!(s, "gb_brk$b");
        let q = parse_line(&s, "伯克希尔B,587.84,0.41,t,2.42,586.8,588.5,585.76,596,464,1234,0,0,0,16.2,0,0,0,0,0,0,589.49,0,0,t,Dec 24 01:00PM EST,585.42,0,1,2026,735").unwrap();
        assert_eq!(
            (q.code.as_str(), q.price, q.prev_close, q.volume, q.amount),
            ("BRK.B", 587.84, 585.42, 1234.0, 735.0)
        );
        assert_eq!(q.pe, None);
        assert_eq!(q.as_of.as_deref(), Some("2026-12-24 13:00"));
        assert_eq!(
            us_time("2026", "Mar 2 12:42PM EST").as_deref(),
            Some("2026-03-02 12:42")
        );
        let hk = parse_line("rt_hk00700", "TENCENT,腾讯控股,358,359,359,349.6,350.6,-8.4,-2.34,350.6,350.8,4869269760,13790581,12.75").unwrap();
        assert_eq!(
            (hk.code.as_str(), hk.price, hk.prev_close, hk.high, hk.low),
            ("00700", 350.6, 359.0, 359.0, 349.6)
        );
        assert!(parse_line("gb_aapl", "").is_none());
    }
}
