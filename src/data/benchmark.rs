//! 指数别名和缓存。000001 等代码与股票重名，指数缓存必须包含市场和类型。
use super::{normalize_code, source, KLine, Market, Period, Store};

/// 把用户输入(别名或代码)解析为 (指数代码, 显示名, 市场)。未知返回 None。
pub fn resolve(input: &str) -> Option<(&'static str, &'static str, Market)> {
    let s = input.trim().to_lowercase();
    let r = match s.as_str() {
        "hs300" | "000300" | "沪深300" | "沪深300指数" => ("000300", "沪深300", Market::SH),
        "zz500" | "000905" | "中证500" => ("000905", "中证500", Market::SH),
        "zz1000" | "000852" | "中证1000" => ("000852", "中证1000", Market::SH),
        "sh" | "sse" | "000001" | "上证指数" | "上证" => ("000001", "上证指数", Market::SH),
        "sz" | "399001" | "深证成指" | "深证" => ("399001", "深证成指", Market::SZ),
        "cyb" | "399006" | "创业板指" | "创业板" => ("399006", "创业板指", Market::SZ),
        "kc50" | "000688" | "科创50" => ("000688", "科创50", Market::SH),
        "sp500" | "spx" | "^gspc" | ".inx" | "标普500" => (".INX", "标普500", Market::US),
        "nasdaq" | "ixic" | "^ixic" | ".ixic" | "纳斯达克" | "纳指" => {
            (".IXIC", "纳斯达克综合", Market::US)
        }
        "ndx" | "nasdaq100" | "^ndx" | ".ndx" | "纳斯达克100" => {
            (".NDX", "纳斯达克100", Market::US)
        }
        "dji" | "djia" | "^dji" | ".dji" | "道琼斯" => (".DJI", "道琼斯工业", Market::US),
        "hsi" | "^hsi" | "恒指" | "恒生指数" => ("HSI", "恒生指数", Market::HK),
        _ => return None,
    };
    Some(r)
}

/// 按标的代码/市场自动选默认基准别名(供持仓基准对比,可被 --benchmark 覆盖)。
/// 科创板股票 688* / 科创板 ETF 588*·589* → 科创50;创业板 3* → 创业板指;其余 → 沪深300。
/// 港股默认恒生指数，美股默认标普500。
pub fn benchmark_for(code: &str, market: Market) -> Option<&'static str> {
    match market {
        Market::HK => return Some("hsi"),
        Market::US => return Some("sp500"),
        Market::SH | Market::SZ => {}
    }
    if code.starts_with("688") || code.starts_with("588") || code.starts_with("589") {
        Some("kc50")
    } else if code.starts_with('3') {
        Some("cyb")
    } else {
        Some("hs300")
    }
}

/// CLI 代码入口解析,在股票/基金/港股之外额外识别指数:
/// - 交易所前缀 `sh000001`/`sz399001` → 强制市场,消解指数与同码股票的歧义
///   (上证指数 secid `1.000001` vs 平安银行 `0.000001`)。
/// - 指数别名/中文名 `上证指数`/`sh`/`hs300`/`kc50` → 走 [`resolve`] 别名表。
/// - 其余(含裸 6 位数字)交回 [`normalize_code`]:裸 `000001` 仍是平安银行,不抢成指数。
pub fn resolve_input(input: &str) -> Option<(String, Market)> {
    let t = input.trim();
    if let Some(r) = parse_exchange_prefix(t) {
        return Some(r);
    }
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return normalize_code(t);
    }
    if let Some((code, _, market)) = resolve(t) {
        return Some((code.to_string(), market));
    }
    normalize_code(t)
}

/// 解析 `shXXXXXX`/`szXXXXXX`(X 为 6 位数字)显式前缀 → (代码, 市场)。
/// `sh`/`sz` 单独(其后非 6 位数字)不算前缀,让位给别名表(`sh` = 上证指数)。
fn parse_exchange_prefix(input: &str) -> Option<(String, Market)> {
    let lower = input.to_lowercase();
    let market = if lower.starts_with("sh") {
        Market::SH
    } else if lower.starts_with("sz") {
        Market::SZ
    } else {
        return None;
    };
    let rest = &lower[2..];
    (rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_digit()))
        .then(|| (rest.to_string(), market))
}

pub fn is_index(code: &str, market: Market) -> bool {
    resolve(code).is_some_and(|(c, _, m)| c == code && m == market)
        || normalize_code(code).is_none_or(|(_, m)| m != market)
}

pub fn cache_key(code: &str, market: Market) -> String {
    format!("index:{}:{code}", market.as_str())
}

/// 对比交易日（分钟线为当地时刻）而不是只看起止值。两次回测可能分别
/// 缓存了年初和年末，不能将中间缺失的几个月直接当成指数横盘。
fn covers(bars: &[KLine], dates: &[String]) -> bool {
    let mut bars = bars.iter();
    dates.len() >= 2
        && dates
            .iter()
            .all(|date| bars.any(|b| b.date == *date && b.close > 0.0))
}

pub async fn fetch(
    store: &mut Store,
    input: &str,
    period: Period,
    dates: &[String],
) -> Option<(String, String, Vec<KLine>)> {
    let (code, name, market) = resolve(input)?;
    let (start, end) = (dates.first()?.as_str(), dates.last()?.as_str());
    if start >= end {
        return None;
    }
    let key = cache_key(code, market);
    let mut bars = store
        .get_klines(&key, period, Some(start), Some(end))
        .ok()?;
    if !covers(&bars, dates) {
        let beg = start.get(..10)?.replace('-', "");
        let stop = end.get(..10)?.replace('-', "");
        let mut batch = source::fetch_klines(code, market, period, &beg, &stop)
            .await
            .ok()?;
        for k in &mut batch.bars {
            k.code.clone_from(&key);
        }
        store
            .upsert_klines(&batch.bars, period, batch.source)
            .ok()?;
        bars = store
            .get_klines(&key, period, Some(start), Some(end))
            .ok()?;
        if !covers(&bars, dates) {
            return None;
        }
    }
    Some((code.to_string(), name.to_string(), bars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_cached_ranges_do_not_cover_the_gap() {
        let bar = |date: &str| KLine {
            code: ".INX".into(),
            date: date.into(),
            open: 10.0,
            high: 10.0,
            low: 10.0,
            close: 10.0,
            volume: 0.0,
            amount: 0.0,
            turnover: None,
        };
        let dates = ["d1".into(), "d2".into(), "d3".into()];
        assert!(!covers(&[bar("d1"), bar("d3")], &dates));
        assert!(covers(&[bar("d1"), bar("d2"), bar("d3")], &dates));
        assert!(covers(
            &[bar("d0"), bar("d1"), bar("d2"), bar("d3")],
            &dates
        ));
    }

    #[test]
    fn benchmark_for_by_board() {
        assert_eq!(benchmark_for("601677", Market::SH), Some("hs300")); // 沪市主板
        assert_eq!(benchmark_for("000858", Market::SZ), Some("hs300")); // 深市主板
        assert_eq!(benchmark_for("688111", Market::SH), Some("kc50")); // 科创板股票
        assert_eq!(benchmark_for("588000", Market::SH), Some("kc50")); // 科创50 ETF
        assert_eq!(benchmark_for("589850", Market::SH), Some("kc50")); // 科创板 ETF
        assert_eq!(benchmark_for("300750", Market::SZ), Some("cyb")); // 创业板
        assert_eq!(benchmark_for("00700", Market::HK), Some("hsi"));
        assert_eq!(benchmark_for("AAPL", Market::US), Some("sp500"));
    }

    #[test]
    fn index_aliases_do_not_shadow_explicit_tickers() {
        assert_eq!(resolve_input("sp500"), Some((".INX".into(), Market::US)));
        assert_eq!(resolve_input("nasdaq"), Some((".IXIC".into(), Market::US)));
        assert_eq!(resolve_input("恒生指数"), Some(("HSI".into(), Market::HK)));
        assert_eq!(resolve_input("US:SH"), Some(("SH".into(), Market::US)));
        assert_eq!(resolve_input("SH.US"), Some(("SH".into(), Market::US)));
        assert!(is_index("000001", Market::SH));
        assert!(!is_index("000001", Market::SZ));
        assert!(is_index("HSI", Market::HK));
        assert!(!is_index("HSI", Market::US));
        assert!(!is_index("SHOP", Market::US));
        assert_ne!(cache_key("000001", Market::SH), "000001");
    }

    #[test]
    fn resolve_aliases_and_market() {
        assert_eq!(resolve("hs300"), Some(("000300", "沪深300", Market::SH)));
        assert_eq!(resolve("000300"), Some(("000300", "沪深300", Market::SH)));
        assert_eq!(resolve("ZZ500"), Some(("000905", "中证500", Market::SH)));
        assert_eq!(resolve("cyb"), Some(("399006", "创业板指", Market::SZ)));
        assert_eq!(resolve("sz"), Some(("399001", "深证成指", Market::SZ)));
        assert!(resolve("不存在").is_none());
    }

    #[test]
    fn resolve_input_index_vs_same_coded_stock() {
        // 交易所前缀强制市场:区分同码指数与股票
        let sh = |c: &str| Some((c.to_string(), Market::SH));
        let sz = |c: &str| Some((c.to_string(), Market::SZ));
        assert_eq!(resolve_input("sh000001"), sh("000001")); // 上证指数,非平安银行
        assert_eq!(resolve_input("SH000688"), sh("000688")); // 科创50,大小写不敏感
        assert_eq!(resolve_input("sz399001"), sz("399001")); // 深证成指
        assert_eq!(resolve_input("sh600519"), sh("600519")); // 前缀对普通股也生效

        // 指数别名/中文名
        assert_eq!(resolve_input("上证指数"), sh("000001"));
        assert_eq!(resolve_input("hs300"), sh("000300"));
        assert_eq!(resolve_input("kc50"), sh("000688"));
        assert_eq!(resolve_input("sh"), sh("000001")); // 单独 sh = 上证指数

        // 裸 6 位数字仍当股票,不被同码指数别名抢走
        assert_eq!(resolve_input("000001"), sz("000001")); // 平安银行
        assert_eq!(resolve_input("000688"), sz("000688")); // 国城矿业
        assert_eq!(resolve_input("600519"), sh("600519"));

        // 港股与无效输入透传给 normalize_code
        assert_eq!(resolve_input("hk00700"), Some(("00700".into(), Market::HK)));
        assert!(resolve_input("无效").is_none());
    }
}
