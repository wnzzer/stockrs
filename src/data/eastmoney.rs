use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::Value;

use super::source::{http_client, KlineSource, QuoteSource};
use super::{KLine, Market, Period, Quote};

const KLINE_URL: &str = "https://push2his.eastmoney.com/api/qt/stock/kline/get";
const ULIST_URL: &str = "https://push2.eastmoney.com/api/qt/ulist.np/get";

pub struct Eastmoney;

/// 美股有多个市场编号，不能把所有股票都写死为 105。批量接口可一次提交
/// 所有候选，只有匹配的交易所返回数据。类别股 BRK.B 在东财写作 BRK_B。
fn secids(code: &str, market: Market) -> Vec<String> {
    match market {
        Market::SH => vec![format!("1.{code}")],
        Market::SZ => vec![format!("0.{code}")],
        Market::HK if code == "HSI" => vec!["100.HSI".into()],
        Market::HK => vec![format!("116.{code}")],
        Market::US if code.starts_with('.') => Vec::new(),
        Market::US => [105, 106, 107]
            .iter()
            .map(|m| format!("{m}.{}", code.replace('.', "_")))
            .collect(),
    }
}

fn identity(d: &Value) -> Option<(String, Market)> {
    let code = d["f12"].as_str()?;
    let market = match d["f13"].as_u64()? {
        1 => Market::SH,
        0 => Market::SZ,
        116 => Market::HK,
        100 if code == "HSI" => Market::HK,
        105..=107 => Market::US,
        _ => return None,
    };
    Some((code.replace('_', "."), market))
}

#[async_trait]
impl KlineSource for Eastmoney {
    fn name(&self) -> &'static str {
        "eastmoney"
    }

    /// 拉取K线（前复权）。东财 klines 字段顺序由 fields2 决定，这里固定为：
    /// 日期,开,收,高,低,成交量,成交额,振幅,涨跌幅,涨跌额,换手率。
    /// 分钟线只是 klt 不同,响应结构与日线完全一致(date 字段带 " HH:MM")。
    async fn klines(
        &self,
        code: &str,
        market: Market,
        period: Period,
        beg: &str,
        end: &str,
    ) -> Result<(String, Vec<KLine>)> {
        anyhow::ensure!(market != Market::US, "东财K线未指定美股交易所");
        let secid = secids(code, market).pop().context("东财无法识别标的")?;
        let resp = http_client()?
            .get(KLINE_URL)
            .query(&[
                ("secid", secid.as_str()),
                ("fields1", "f1,f2,f3,f4,f5,f6"),
                ("fields2", "f51,f52,f53,f54,f55,f56,f57,f58,f59,f60,f61"),
                ("klt", period.eastmoney_klt()),
                ("fqt", "1"),
                ("beg", beg),
                ("end", end),
            ])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;

        let json: Value = serde_json::from_str(&resp).context("解析东财K线响应失败")?;
        let data = json
            .get("data")
            .filter(|d| !d.is_null())
            .ok_or_else(|| anyhow!("东财返回空数据，代码 {} 可能不存在", code))?;

        let name = data
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let empty = Vec::new();
        let raw = data
            .get("klines")
            .and_then(Value::as_array)
            .unwrap_or(&empty);

        let mut out = Vec::with_capacity(raw.len());
        for item in raw {
            let s = item.as_str().unwrap_or("");
            let f: Vec<&str> = s.split(',').collect();
            if f.len() < 11 {
                continue;
            }
            out.push(KLine {
                code: code.to_string(),
                date: f[0].to_string(),
                open: parse_f(f[1]),
                close: parse_f(f[2]),
                high: parse_f(f[3]),
                low: parse_f(f[4]),
                volume: parse_f(f[5]),
                amount: parse_f(f[6]),
                turnover: f[10].parse::<f64>().ok(),
            });
        }
        Ok((name, out))
    }
}

#[async_trait]
impl QuoteSource for Eastmoney {
    fn name(&self) -> &'static str {
        "eastmoney"
    }

    async fn quote(&self, code: &str, market: Market) -> Result<Quote> {
        self.quotes(&[(code.to_string(), market)])
            .await?
            .into_iter()
            .find(|q| q.code == code && q.market == market)
            .ok_or_else(|| anyhow!("东财行情无数据，代码 {code}"))
    }

    /// 东财 ulist.np 批量行情，secids 逗号分隔一次拿多只。价格字段按 f1 缩放。
    async fn quotes(&self, reqs: &[(String, Market)]) -> Result<Vec<Quote>> {
        if reqs.is_empty() {
            return Ok(Vec::new());
        }
        let secids = reqs
            .iter()
            .flat_map(|(c, m)| secids(c, *m))
            .collect::<Vec<_>>()
            .join(",");
        anyhow::ensure!(!secids.is_empty(), "东财不支持所选指数");
        let resp = http_client()?
            .get(ULIST_URL)
            .query(&[
                // f1 = 价格小数位数（股票 2、基金常见 3），价格字段需按它缩放
                // f9=市盈率 f23=市净率(均按 100 缩放)
                (
                    "fields",
                    "f1,f2,f3,f4,f5,f6,f8,f9,f12,f13,f14,f15,f16,f17,f18,f23,f124",
                ),
                ("secids", secids.as_str()),
            ])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;

        let json: Value = serde_json::from_str(&resp).context("解析东财批量行情失败")?;
        Ok(json
            .pointer("/data/diff")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(parse_quote)
            .collect())
    }
}

fn parse_quote(d: &Value) -> Option<Quote> {
    let (code, market) = identity(d)?;
    let num = |k: &str| d.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let decimals = d["f1"].as_i64().unwrap_or(2);
    if !(0..=8).contains(&decimals) {
        return None;
    }
    let scale = 10f64.powi(decimals as i32);
    let price = |k: &str| num(k) / scale;
    let valuation = |k: &str| d.get(k)?.as_f64().filter(|v| *v != 0.0).map(|v| v / 100.0);
    Some(Quote {
        code,
        market,
        as_of: d["f124"]
            .as_i64()
            .and_then(|t| crate::utils::date::quote_timestamp(t, market.currency())),
        name: d["f14"].as_str().unwrap_or_default().to_string(),
        price: price("f2"),
        prev_close: price("f18"),
        open: price("f17"),
        high: price("f15"),
        low: price("f16"),
        change: price("f4"),
        change_pct: num("f3") / 10000.0,
        volume: num("f5"),
        amount: num("f6"),
        turnover: d["f8"].as_f64().map(|v| v / 100.0),
        pe: valuation("f9"),
        pb: valuation("f23"),
    })
}

fn parse_f(s: &str) -> f64 {
    s.parse::<f64>().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_prices_and_ratios_use_different_scales() {
        let row = serde_json::json!({
            "f1":3, "f2":587840, "f3":41, "f4":2420, "f5":1251978,
            "f6":735367072.0, "f8":9, "f9":1620, "f12":"BRK_B", "f13":106,
            "f15":588500, "f16":585760, "f17":586800, "f18":585420, "f23":164
        });
        let q = parse_quote(&row).unwrap();
        assert_eq!((q.code.as_str(), q.market), ("BRK.B", Market::US));
        assert_eq!(
            (q.price, q.prev_close, q.change_pct),
            (587.84, 585.42, 0.0041)
        );
        assert_eq!((q.pe, q.pb), (Some(16.2), Some(1.64)));
        assert!(q.as_of.is_none());
    }

    #[test]
    fn venues_and_class_shares() {
        assert_eq!(secids("161226", Market::SZ), ["0.161226"]);
        assert_eq!(secids("600519", Market::SH), ["1.600519"]);
        assert_eq!(secids("00700", Market::HK), ["116.00700"]);
        assert_eq!(
            secids("BRK.B", Market::US),
            ["105.BRK_B", "106.BRK_B", "107.BRK_B"]
        );
        for (id, code, expected) in [
            (105, "AAPL", "AAPL"),
            (106, "BRK_B", "BRK.B"),
            (107, "SPY", "SPY"),
        ] {
            assert_eq!(
                identity(&serde_json::json!({"f12": code, "f13":id})),
                Some((expected.to_string(), Market::US))
            );
        }
    }
}
