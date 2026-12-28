use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;

use super::{eastmoney::Eastmoney, sina::Sina, tencent::Tencent, xueqiu::Xueqiu, yahoo::Yahoo};
use super::{KLine, Market, Period, Quote};

/// 带超时的共享 HTTP 客户端。超时是故障切换能生效的前提：
/// 某个源卡住时必须尽快失败，才能切到下一个源。
pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (stockrs)")
        .timeout(Duration::from_secs(10))
        .build()
        .context("构建 HTTP 客户端失败")
}

/// 实时行情数据源。
#[async_trait]
pub trait QuoteSource: Send + Sync {
    fn name(&self) -> &'static str;
    async fn quote(&self, code: &str, market: Market) -> Result<Quote>;

    /// 批量行情。默认逐个请求；支持批量接口的源应覆盖此方法，
    /// 把 N 个请求压成 1 个（治本，几乎不会被限流）。
    async fn quotes(&self, reqs: &[(String, Market)]) -> Result<Vec<Quote>> {
        let mut out = Vec::with_capacity(reqs.len());
        for (code, market) in reqs {
            out.push(self.quote(code, *market).await?);
        }
        Ok(out)
    }
}

/// K线数据源。beg/end 为 "YYYYMMDD"，"0" 表示不限。period 指定日线/分钟线。
/// 某些源不支持分钟线时应对 intraday 周期返回 Err,由故障切换转下一个源。
#[async_trait]
pub trait KlineSource: Send + Sync {
    fn name(&self) -> &'static str;
    async fn klines(
        &self,
        code: &str,
        market: Market,
        period: Period,
        beg: &str,
        end: &str,
    ) -> Result<(String, Vec<KLine>)>;
}

/// 分市场选择首选源。沪深在东财缺失的代码会和港美股一起交给腾讯批量补齐。
type QuoteStage = (&'static dyn QuoteSource, fn(Market) -> bool);
const QUOTE_STAGES: &[QuoteStage] = &[
    (&Eastmoney, |m| matches!(m, Market::SH | Market::SZ)),
    (&Tencent, |_| true),
    (&Eastmoney, |m| matches!(m, Market::HK | Market::US)),
    (&Xueqiu, |_| true),
    (&Sina, |_| true),
];

/// 明确区分行情和历史数据能力。新浪 CN_MarketData 不接受港美股，
/// 雪球 K 线的时间转换仅适用于 UTC+8 市场。
fn kline_sources(market: Market, period: Period) -> &'static [&'static dyn KlineSource] {
    match (market, period.is_intraday()) {
        (Market::US, true) => &[&Yahoo],
        (Market::US, false) => &[&Yahoo, &Tencent],
        (Market::HK, true) => &[&Eastmoney, &Xueqiu, &Yahoo],
        (Market::HK, false) => &[&Eastmoney, &Tencent, &Xueqiu, &Yahoo],
        (Market::SH | Market::SZ, true) => &[&Eastmoney, &Xueqiu, &Sina],
        (Market::SH | Market::SZ, false) => &[&Eastmoney, &Tencent, &Xueqiu, &Sina],
    }
}

/// 可用行情源名字（`quote --source` 的取值，也用于报错提示）。
pub const QUOTE_SOURCE_NAMES: &[&str] = &["eastmoney", "tencent", "xueqiu", "sina"];

/// 按名字取单个行情源，供 `--source` 强制指定（不做故障切换）。
fn quote_source_by_name(name: &str) -> Option<&'static dyn QuoteSource> {
    match name.trim().to_ascii_lowercase().as_str() {
        "eastmoney" | "em" | "dongcai" => Some(&Eastmoney),
        "tencent" | "qq" => Some(&Tencent),
        "xueqiu" | "xq" => Some(&Xueqiu),
        "sina" | "sn" => Some(&Sina),
        _ => None,
    }
}

/// 一次下载的行情与来源必须一起传递，增量更新依赖来源判断复权口径。
pub struct KlineBatch {
    pub name: String,
    pub bars: Vec<KLine>,
    pub source: &'static str,
}

/// 依次尝试市场和周期可用的 K 线源，返回首个成功结果。
pub async fn fetch_klines(
    code: &str,
    market: Market,
    period: Period,
    beg: &str,
    end: &str,
) -> Result<KlineBatch> {
    let mut errs = Vec::new();
    for src in kline_sources(market, period) {
        match src.klines(code, market, period, beg, end).await {
            Ok((name, bars)) if !bars.is_empty() => {
                return Ok(KlineBatch {
                    name,
                    bars,
                    source: src.name(),
                })
            }
            Ok(_) => errs.push(format!("  [{}] 返回空数据", src.name())),
            Err(e) => errs.push(format!("  [{}] {}", src.name(), e)),
        }
    }
    Err(anyhow!(
        "{code} 所有{}数据源均失败：\n{}",
        period.label(),
        errs.join("\n")
    ))
}

/// 批量行情，带故障切换：优先用批量接口一次拿多只；某源缺失的代码
/// 交给下一个源补齐。返回 (成功的行情+来源, 全源都拿不到的代码)。
pub async fn fetch_quotes(
    reqs: &[(String, Market)],
) -> Result<(Vec<(Quote, &'static str)>, Vec<String>)> {
    fetch_quotes_with(QUOTE_STAGES, reqs).await
}

/// 只用指定的一个源取批量行情（`quote --source`）：不做故障切换，
/// 失败时把该源的真实错误抛出来——强制指定了源就不该再把错误咽掉。
pub async fn fetch_quotes_from(
    name: &str,
    reqs: &[(String, Market)],
) -> Result<(Vec<(Quote, &'static str)>, Vec<String>)> {
    let src = quote_source_by_name(name).ok_or_else(|| {
        anyhow!(
            "未知行情源 {}，可选：{}",
            name,
            QUOTE_SOURCE_NAMES.join(" / ")
        )
    })?;
    fetch_quotes_with(&[(src, |_| true)], reqs).await
}

async fn fetch_quotes_with(
    stages: &[QuoteStage],
    reqs: &[(String, Market)],
) -> Result<(Vec<(Quote, &'static str)>, Vec<String>)> {
    // 000001 在沪深各有一个标的。只按 code 去重会把银行和上证指数合并。
    let mut found = HashMap::new();
    let mut seen = HashSet::new();
    let mut remaining: Vec<_> = reqs.iter().filter(|r| seen.insert(*r)).cloned().collect();
    let mut errs = Vec::new();

    for &(src, eligible) in stages {
        if remaining.is_empty() {
            break;
        }
        let batch: Vec<_> = remaining
            .iter()
            .filter(|(_, m)| eligible(*m))
            .cloned()
            .collect();
        if batch.is_empty() {
            continue;
        }
        match src.quotes(&batch).await {
            Ok(quotes) => {
                let requested: HashSet<_> = batch.iter().collect();
                for q in quotes {
                    let key = (q.code.clone(), q.market);
                    if q.price.is_finite() && q.price > 0.0 && requested.contains(&key) {
                        found.entry(key).or_insert((q, src.name()));
                    }
                }
                remaining.retain(|key| !found.contains_key(key));
            }
            Err(e) => errs.push(format!("  [{}] {}", src.name(), e)),
        }
    }
    if found.is_empty() && !reqs.is_empty() {
        if errs.is_empty() {
            return Err(anyhow!("未查到行情，请检查代码及所选数据源"));
        }
        return Err(anyhow!("所有行情源均失败：\n{}", errs.join("\n")));
    }

    let ordered = reqs.iter().filter_map(|key| found.remove(key)).collect();
    let failed = remaining.into_iter().map(|(c, _)| c).collect();
    Ok((ordered, failed))
}

/// 指数退避 + 抖动重试。抖动打散并发请求的发出时刻，避免整点齐射。
pub async fn with_retry<T, F, Fut>(tries: u32, mut f: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut attempt = 0u32;
    loop {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                attempt += 1;
                if attempt >= tries {
                    return Err(e);
                }
                // 300ms, 600ms, 1200ms... 各加 0~300ms 抖动
                let backoff = 300u64 * (1 << (attempt - 1)) + jitter_ms(300);
                tokio::time::sleep(Duration::from_millis(backoff)).await;
            }
        }
    }
}

/// 无依赖的伪随机抖动，取系统时间纳秒对 span 取模。
pub fn jitter_ms(span: u64) -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| (d.subsec_nanos() as u64) % span.max(1))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 联网烟雾测试，默认忽略：cargo test -- --ignored
    #[tokio::test]
    #[ignore]
    async fn tencent_quote_live() {
        let q = Tencent.quote("600519", Market::SH).await.unwrap();
        assert!(q.price > 0.0 && q.high >= q.low);
    }

    #[tokio::test]
    #[ignore]
    async fn sina_quote_live() {
        let q = Sina.quote("600519", Market::SH).await.unwrap();
        assert!(q.price > 0.0 && q.high >= q.low);
    }

    #[tokio::test]
    #[ignore]
    async fn tencent_kline_live() {
        let (_, ks) = Tencent
            .klines("600519", Market::SH, Period::Day, "20240101", "20240201")
            .await
            .unwrap();
        assert!(!ks.is_empty());
        assert!(ks[0].close > 0.0);
    }

    #[tokio::test]
    #[ignore]
    async fn sina_kline_live() {
        let (_, ks) = Sina
            .klines("600519", Market::SH, Period::Day, "0", "0")
            .await
            .unwrap();
        assert!(!ks.is_empty());
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[tokio::test]
    #[ignore]
    async fn eastmoney_batch_live() {
        let q = Eastmoney
            .quotes(&[("600519".into(), Market::SH), ("000858".into(), Market::SZ)])
            .await
            .unwrap();
        assert_eq!(q.len(), 2);
        assert!(q.iter().all(|x| x.price > 0.0 && x.high >= x.low));
    }

    #[tokio::test]
    #[ignore]
    async fn tencent_batch_live() {
        let q = Tencent
            .quotes(&[("600519".into(), Market::SH), ("000858".into(), Market::SZ)])
            .await
            .unwrap();
        assert_eq!(q.len(), 2);
        assert!(q.iter().all(|x| x.price > 0.0 && x.high >= x.low));
    }

    #[tokio::test]
    #[ignore]
    async fn sina_batch_live() {
        let q = Sina
            .quotes(&[("600519".into(), Market::SH), ("000858".into(), Market::SZ)])
            .await
            .unwrap();
        assert_eq!(q.len(), 2);
        assert!(q.iter().all(|x| x.price > 0.0 && x.high >= x.low));
    }
}

#[cfg(test)]
mod market_tests {
    use super::*;

    #[test]
    fn kline_chain_skips_incompatible_sources() {
        let names = |m, p| {
            kline_sources(m, p)
                .iter()
                .map(|s| s.name())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Market::US, Period::Day), ["yahoo", "tencent"]);
        assert_eq!(names(Market::US, Period::Min1), ["yahoo"]);
        assert_eq!(
            names(Market::SH, Period::Day),
            ["eastmoney", "tencent", "xueqiu", "sina"]
        );
        assert!(!names(Market::HK, Period::Min5).contains(&"sina"));
    }

    struct TestFeed(&'static str, f64);
    #[async_trait]
    impl QuoteSource for TestFeed {
        fn name(&self) -> &'static str {
            self.0
        }

        async fn quote(&self, code: &str, market: Market) -> Result<Quote> {
            Ok(Quote {
                as_of: None,
                code: code.to_string(),
                market,
                name: String::new(),
                price: self.1,
                prev_close: 1.0,
                open: 1.0,
                high: 1.0,
                low: 1.0,
                volume: 0.0,
                amount: 0.0,
                turnover: None,
                pe: None,
                pb: None,
                change: 0.0,
                change_pct: 0.0,
            })
        }
    }

    #[tokio::test]
    async fn batch_preserves_order_and_market_and_retries_zero_prices() {
        let stages: &[QuoteStage] = &[
            (&TestFeed("invalid", 0.0), |_| true),
            (&TestFeed("shanghai", 2.0), |m| m == Market::SH),
            (&TestFeed("other", 3.0), |m| m != Market::HK),
        ];
        let (got, missing) = fetch_quotes_with(
            stages,
            &[
                ("AAPL".into(), Market::US),
                ("000001".into(), Market::SZ),
                ("000001".into(), Market::SH),
                ("00700".into(), Market::HK),
                ("AAPL".into(), Market::US),
                ("00700".into(), Market::HK),
            ],
        )
        .await
        .unwrap();
        assert_eq!(missing, ["00700"]);
        assert_eq!(
            got.iter().map(|(q, s)| (q.market, *s)).collect::<Vec<_>>(),
            [
                (Market::US, "other"),
                (Market::SZ, "other"),
                (Market::SH, "shanghai")
            ]
        );
    }

    #[tokio::test]
    #[ignore]
    async fn us_tencent_live() {
        let (qs, missing) = fetch_quotes_from(
            "tencent",
            &[
                ("AAPL".into(), Market::US),
                ("BRK.B".into(), Market::US),
                ("SPY".into(), Market::US),
                ("00700".into(), Market::HK),
                ("600519".into(), Market::SH),
            ],
        )
        .await
        .unwrap();
        assert!(missing.is_empty());
        assert_eq!(qs.len(), 5);
        assert!(qs
            .iter()
            .all(|(q, _)| q.price > 0.0 && q.prev_close > 0.0 && q.high >= q.low));
        let (_, bars) = Tencent
            .klines("BRK.B", Market::US, Period::Day, "20240102", "20240105")
            .await
            .unwrap();
        assert_eq!(bars.len(), 4);
        assert_eq!(bars[0].code, "BRK.B");
        assert_eq!(bars[0].date, "2024-01-02");
    }
}
