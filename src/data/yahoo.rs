//! Yahoo Chart 提供美股长历史及常规时段分钟线。日线只给复权收盘价，
//! 用同一天的 adjclose / close 同步调整开高低，成交量保持股数。
use anyhow::{anyhow, bail, ensure, Context, Result};
use async_trait::async_trait;
use serde_json::Value;

use super::source::{http_client, KlineSource};
use super::{KLine, Market, Period};
use crate::utils::date::{dash_date, format_epoch, now_ms, parse_ymd};

pub struct Yahoo;

fn symbol(code: &str, market: Market) -> Result<String> {
    Ok(match (market, code) {
        (Market::US, ".INX") => "^GSPC".into(),
        (Market::US, ".IXIC") => "^IXIC".into(),
        (Market::US, ".DJI") => "^DJI".into(),
        (Market::US, ".NDX") => "^NDX".into(),
        (Market::US, _) => code.replace('.', "-"),
        (Market::HK, "HSI") => "^HSI".into(),
        (Market::HK, _) => format!("{}.HK", code.strip_prefix('0').unwrap_or(code)),
        _ => bail!("Yahoo 源仅用于港美股"),
    })
}

fn interval(period: Period) -> &'static str {
    match period {
        Period::Day => "1d",
        Period::Min1 => "1m",
        Period::Min5 => "5m",
        Period::Min15 => "15m",
        Period::Min30 => "30m",
        Period::Min60 => "60m",
    }
}

#[async_trait]
impl KlineSource for Yahoo {
    fn name(&self) -> &'static str {
        "yahoo"
    }

    async fn klines(
        &self,
        code: &str,
        market: Market,
        period: Period,
        beg: &str,
        end: &str,
    ) -> Result<(String, Vec<KLine>)> {
        // Yahoo 原生 1h 会把港股午后首根标成 12:30，美股半日市的最后半小时
        // 也可能整根为 null。两地均由 30m 合成，午休后重置起点并保留收市尾段。
        let hourly = period == Period::Min60;
        let period = if hourly { Period::Min30 } else { period };
        let ticker = symbol(code, market)?;
        let client = http_client()?;
        let mut query = vec![
            ("interval", interval(period).to_owned()),
            ("includePrePost", "false".to_owned()),
            ("includeAdjustedClose", "true".to_owned()),
        ];
        let (beg, end) = (dash_date(beg), dash_date(end));
        if period.is_intraday() {
            // 分钟数据有滚动窗口，超出范围的 period1 会令整个请求失败。
            let range = if period == Period::Min1 { "5d" } else { "1mo" };
            query.push(("range", range.to_owned()));
        } else {
            // 两地常规交易时段均在同一 UTC 日期内。period2 为不含的上界。
            let start = parse_ymd(&beg).unwrap_or(0) * 86_400;
            let now = now_ms() / 1000;
            let stop = parse_ymd(&end)
                .map(|d| (d + 1) * 86_400)
                .unwrap_or(now)
                .min(now);
            query.push(("period1", start.to_string()));
            query.push(("period2", stop.to_string()));
        }
        let get = |host| {
            let url = format!("https://{host}.finance.yahoo.com/v8/finance/chart/{ticker}");
            let req = client.get(url).query(&query);
            async move { req.send().await?.error_for_status()?.json::<Value>().await }
        };
        // 两个 Chart 入口返回同一种复权口径。只在连接、超时或服务端故障时切换，
        // 标的不存在、访问限制等客户端错误不重复请求。
        let json = match get("query1").await {
            Err(e)
                if e.is_timeout()
                    || e.is_connect()
                    || e.status().is_some_and(|s| s.is_server_error()) =>
            {
                get("query2")
                    .await
                    .with_context(|| format!("Yahoo Chart 主入口失败（{e}），备用入口也失败"))?
            }
            other => other.context("获取 Yahoo Chart 响应失败")?,
        };
        let (name, bars) = parse_chart(&json, code, market, period, &beg, &end)?;
        Ok((
            name,
            if hourly {
                aggregate_hourly(bars, market)
            } else {
                bars
            },
        ))
    }
}

fn aggregate_hourly(bars: Vec<KLine>, market: Market) -> Vec<KLine> {
    let mut hours: Vec<KLine> = Vec::new();
    for mut bar in bars {
        // 输入是 parse_chart 已筛选的交易时段 30 分线。常规时段以 09:30
        // 为锚点，港股下午以 13:00 为锚点。
        let t = &bar.date[11..];
        let start = match (market, t) {
            (_, "09:30" | "10:00") => "09:30",
            (_, "10:30" | "11:00") => "10:30",
            (_, "11:30") | (Market::US, "12:00") => "11:30",
            (Market::US, "12:30" | "13:00") => "12:30",
            (Market::US, "13:30" | "14:00") => "13:30",
            (Market::US, "14:30" | "15:00") => "14:30",
            (Market::US, "15:30") => "15:30",
            (Market::HK, "13:00" | "13:30") => "13:00",
            (Market::HK, "14:00" | "14:30") => "14:00",
            (Market::HK, "15:00" | "15:30") => "15:00",
            _ => continue,
        };
        bar.date.replace_range(11.., start);
        if let Some(prev) = hours.last_mut().filter(|k| k.date == bar.date) {
            prev.high = prev.high.max(bar.high);
            prev.low = prev.low.min(bar.low);
            prev.close = bar.close;
            prev.volume += bar.volume;
        } else {
            hours.push(bar);
        }
    }
    hours
}

fn parse_chart(
    json: &Value,
    code: &str,
    market: Market,
    period: Period,
    beg: &str,
    end: &str,
) -> Result<(String, Vec<KLine>)> {
    if let Some(desc) = json
        .pointer("/chart/error/description")
        .and_then(Value::as_str)
    {
        bail!("Yahoo {code} 查询失败，{desc}");
    }
    let result = json
        .pointer("/chart/result/0")
        .ok_or_else(|| anyhow!("Yahoo 未返回 {code}"))?;
    let meta = &result["meta"];
    let ticker = symbol(code, market)?;
    let tz = if market == Market::US {
        "America/New_York"
    } else {
        "Asia/Hong_Kong"
    };
    ensure!(
        meta["symbol"] == ticker
            && meta["currency"] == market.currency().to_string()
            && meta["exchangeTimezoneName"] == tz,
        "Yahoo 返回的标的、币种或时区与 {code} 不符"
    );
    ensure!(
        meta["dataGranularity"] == interval(period)
            || (period == Period::Min60 && meta["dataGranularity"] == "1h"),
        "Yahoo 返回的周期与 {} 不符",
        period.label()
    );
    let name = meta["longName"]
        .as_str()
        .or_else(|| meta["shortName"].as_str())
        .unwrap_or_default()
        .to_string();
    let timestamps = result["timestamp"]
        .as_array()
        .context("Yahoo 缺少时间序列")?;
    let quote = result
        .pointer("/indicators/quote/0")
        .context("Yahoo 缺少 OHLC")?;
    let adjusted = result
        .pointer("/indicators/adjclose/0/adjclose")
        .and_then(Value::as_array);
    if !period.is_intraday() && !ticker.starts_with('^') {
        ensure!(adjusted.is_some(), "Yahoo 未提供 {code} 的复权因子");
    }

    // 每个交易日各自的 start/end/gmtoffset 同时处理夏令时、提前收市。
    // 响应末尾可能附加一行非整点快照，不能让它参与回测。
    let sessions: Vec<_> = meta["tradingPeriods"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|s| {
            Some((
                s["start"].as_i64()?,
                s["end"].as_i64()?,
                s["gmtoffset"].as_i64()?,
            ))
        })
        .collect();
    let mut session = 0;
    let mut missing = 0;
    let mut bars = Vec::with_capacity(timestamps.len());
    for (i, t) in timestamps.iter().enumerate() {
        let Some(t) = t.as_i64().filter(|v| (0..=4_102_444_800).contains(v)) else {
            continue;
        };
        let date = if period.is_intraday() {
            while session < sessions.len() && t >= sessions[session].1 {
                session += 1;
            }
            let Some(&(start, _, offset)) = sessions.get(session) else {
                continue;
            };
            if t < start || (t - start) % (i64::from(period.minutes()) * 60) != 0 {
                continue;
            }
            if !matches!(
                (market, offset),
                (Market::US, -18000 | -14400) | (Market::HK, 28800)
            ) {
                continue;
            }
            let local = format_epoch(t, offset, true);
            let time = &local[11..];
            if !("09:30".."16:00").contains(&time)
                || market == Market::HK && ("12:00".."13:00").contains(&time)
            {
                continue;
            }
            local
        } else {
            format_epoch(t, 0, false)
        };
        let day = &date[..10];
        if (!beg.is_empty() && day < beg) || (!end.is_empty() && day > end) {
            continue;
        }
        let value = |col: &str| quote[col].get(i).and_then(Value::as_f64);
        let (Some(open), Some(high), Some(low), Some(close)) =
            (value("open"), value("high"), value("low"), value("close"))
        else {
            missing += 1;
            continue;
        };
        if open <= 0.0 || low <= 0.0 || high < low || close <= 0.0 {
            missing += 1;
            continue;
        }
        let factor = match adjusted {
            Some(prices) if !period.is_intraday() => {
                let Some(adj) = prices.get(i).and_then(Value::as_f64).filter(|v| *v > 0.0) else {
                    missing += 1;
                    continue;
                };
                adj / close
            }
            _ => 1.0,
        };
        bars.push(KLine {
            code: code.to_string(),
            date,
            open: open * factor,
            high: high * factor,
            low: low * factor,
            close: close * factor,
            volume: value("volume").unwrap_or(0.0),
            amount: 0.0,
            turnover: None,
        });
    }
    bars.dedup_by(|a, b| a.date == b.date);
    ensure!(
        !bars.is_empty(),
        "Yahoo 未返回 {code} 有效的{}数据",
        period.label()
    );
    if missing > 0 {
        eprintln!(
            "Yahoo {code} 有 {missing} 条{}数据缺少有效价格，已跳过，区间可能有缺口",
            period.label()
        );
    }
    Ok((name, bars))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn utc(date: &str, hour: i64, minute: i64) -> i64 {
        parse_ymd(date).unwrap() * 86_400 + hour * 3600 + minute * 60
    }

    #[test]
    fn symbols_are_provider_specific() {
        assert_eq!(symbol("BRK.B", Market::US).unwrap(), "BRK-B");
        assert_eq!(symbol("00700", Market::HK).unwrap(), "0700.HK");
        assert_eq!(symbol("09988", Market::HK).unwrap(), "9988.HK");
        assert_eq!(symbol(".INX", Market::US).unwrap(), "^GSPC");
        assert_eq!(symbol("HSI", Market::HK).unwrap(), "^HSI");
        assert!(symbol("600519", Market::SH).is_err());
    }

    #[test]
    fn daily_adjusts_all_prices_preserves_shares_and_skips_holes() {
        let mut j = json!({"chart":{"result":[{
            "meta":{"symbol":"BRK-B","shortName":"BRK","currency":"USD","exchangeTimezoneName":"America/New_York","dataGranularity":"1d"},
            "timestamp":[utc("2026-06-01",13,30),utc("2026-06-02",13,30),utc("2026-06-03",13,30),utc("2026-06-04",13,30)],
            "indicators":{
                "quote":[{"open":[2,100,null,120],"high":[3,120,109,120],"low":[1,90,101,111],"close":[2,110,102,116],"volume":[3,123,4,88]}],
                "adjclose":[{"adjclose":[1,55,51,116]}]
            }
        }] }});
        let parse = |j: &Value| {
            parse_chart(
                j,
                "BRK.B",
                Market::US,
                Period::Day,
                "2026-06-02",
                "2026-06-03",
            )
        };
        let (name, bars) = parse(&j).unwrap();
        assert_eq!(name, "BRK");
        assert_eq!(bars.len(), 1);
        let k = &bars[0];
        assert_eq!(k.code, "BRK.B");
        assert_eq!(k.date, "2026-06-02");
        assert_eq!(
            (k.open, k.high, k.low, k.close, k.volume),
            (50.0, 60.0, 45.0, 55.0, 123.0)
        );
        j["chart"]["result"][0]["meta"]["currency"] = json!("HKD");
        assert!(parse(&j).is_err());
        j["chart"]["result"][0]["meta"]["currency"] = json!("USD");
        j["chart"]["result"][0]["indicators"]["adjclose"] = Value::Null;
        assert!(parse(&j).is_err());
        assert!(parse(&json!({"chart":{"error":{"description":"No data"}}}))
            .unwrap_err()
            .to_string()
            .contains("No data"));
    }

    #[test]
    fn intraday_respects_dst_early_close_and_drops_extra_snapshots() {
        let summer = utc("2026-10-30", 13, 30);
        let winter = utc("2026-11-27", 14, 30);
        let times = [
            summer - 300,
            summer,
            summer + 300,
            winter,
            winter + 12,
            winter + 205 * 60,
            winter + 210 * 60,
        ];
        let values = vec![10.0; times.len()];
        let j = json!({"chart":{"result":[{
            "meta":{"symbol":"AAPL","currency":"USD","exchangeTimezoneName":"America/New_York","dataGranularity":"5m",
                "tradingPeriods":[[{"start":summer,"end":summer+390*60,"gmtoffset":-14400}],
                    [{"start":winter,"end":winter+210*60,"gmtoffset":-18000}]]},
            "timestamp":times,
            "indicators":{"quote":[{"open":values,"high":values,"low":values,"close":values,"volume":values}]}
        }] }});
        let (_, ks) = parse_chart(&j, "AAPL", Market::US, Period::Min5, "", "").unwrap();
        assert_eq!(
            ks.iter().map(|k| k.date.as_str()).collect::<Vec<_>>(),
            [
                "2026-10-30 09:30",
                "2026-10-30 09:35",
                "2026-11-27 09:30",
                "2026-11-27 12:55"
            ]
        );
    }

    #[test]
    fn hourly_restarts_after_hk_lunch_and_preserves_us_half_day_tail() {
        let make = |t: &str, open: f64| KLine {
            code: "00700".into(),
            date: format!("2026-12-01 {t}"),
            open,
            high: open + 1.0,
            low: open - 1.0,
            close: open + 0.5,
            volume: 20.0,
            amount: 0.0,
            turnover: None,
        };
        let h = aggregate_hourly(
            vec![
                make("11:30", 10.0),
                make("13:00", 11.0),
                make("13:30", 13.0),
            ],
            Market::HK,
        );
        assert_eq!(h.len(), 2);
        assert_eq!(h[1].date, "2026-12-01 13:00");
        assert_eq!(
            (h[1].open, h[1].high, h[1].low, h[1].close, h[1].volume),
            (11.0, 14.0, 10.0, 13.5, 40.0)
        );
        let times = [
            "09:30", "10:00", "10:30", "11:00", "11:30", "12:00", "12:30",
        ];
        let us = aggregate_hourly(times.iter().map(|t| make(t, 100.0)).collect(), Market::US);
        assert_eq!(
            us.iter().map(|k| &k.date[11..]).collect::<Vec<_>>(),
            ["09:30", "10:30", "11:30", "12:30"]
        );
        assert_eq!(us[2].volume, 40.0);
        assert_eq!(us[3].volume, 20.0);
        let afternoon = aggregate_hourly(
            [
                "12:30", "13:00", "13:30", "14:00", "14:30", "15:00", "15:30",
            ]
            .iter()
            .map(|t| make(t, 102.0))
            .collect(),
            Market::US,
        );
        assert_eq!(
            afternoon.iter().map(|k| &k.date[11..]).collect::<Vec<_>>(),
            ["12:30", "13:30", "14:30", "15:30"]
        );
    }

    #[tokio::test]
    #[ignore]
    async fn us_yahoo_live() {
        let (_, day) = Yahoo
            .klines("BRK.B", Market::US, Period::Day, "20240102", "20240105")
            .await
            .unwrap();
        assert_eq!(day.len(), 4);
        assert_eq!(day[0].code, "BRK.B");
        let (_, min) = Yahoo
            .klines("AAPL", Market::US, Period::Min5, "0", "0")
            .await
            .unwrap();
        assert!(min.len() > 78);
        assert!(min.windows(2).all(|w| w[0].date < w[1].date));
        assert!(min
            .iter()
            .all(|b| b.close > 0.0 && ("09:30".."16:00").contains(&&b.date[11..])));
    }
}
