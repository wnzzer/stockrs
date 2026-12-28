//! 股票以规范代码作为 SQLite 键。指数另走 benchmark 的别名解析和独立缓存。
//! 供应商的交易所编号、前后缀只在各自的适配器中使用。
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Market {
    SH,
    SZ,
    HK,
    US,
}

impl Market {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SH => "SH",
            Self::SZ => "SZ",
            Self::HK => "HK",
            Self::US => "US",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "SH" => Some(Self::SH),
            "SZ" => Some(Self::SZ),
            "HK" => Some(Self::HK),
            "US" => Some(Self::US),
            _ => None,
        }
    }

    pub fn currency(self) -> Currency {
        match self {
            Self::SH | Self::SZ => Currency::Cny,
            Self::HK => Currency::Hkd,
            Self::US => Currency::Usd,
        }
    }

    /// 港股优先用 F10 查到的每手股数，只有取不到时才用默认值。
    pub fn default_lot(self) -> i64 {
        match self {
            Self::SH | Self::SZ | Self::HK => 100,
            Self::US => 1,
        }
    }

    pub fn session_minutes(self) -> u32 {
        match self {
            Self::SH | Self::SZ => 240,
            Self::HK => 330,
            Self::US => 390,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Currency {
    Cny,
    Hkd,
    Usd,
}

impl Currency {
    pub const ALL: [Self; 3] = [Self::Cny, Self::Hkd, Self::Usd];

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Cny => "¥",
            Self::Hkd => "HK$",
            Self::Usd => "US$",
        }
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Cny => "CNY",
            Self::Hkd => "HKD",
            Self::Usd => "USD",
        })
    }
}

impl std::str::FromStr for Currency {
    type Err = &'static str;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.to_ascii_uppercase().as_str() {
            "CNY" => Ok(Self::Cny),
            "HKD" => Ok(Self::Hkd),
            "USD" => Ok(Self::Usd),
            _ => Err("币种可选 CNY / HKD / USD"),
        }
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// 沪深股票、场内基金及转债。
fn infer_market(code: &str) -> Option<Market> {
    if code.len() != 6 || !digits(code) {
        return None;
    }
    match code.as_bytes()[0] {
        b'6' | b'9' | b'5' => Some(Market::SH),
        b'1' if code.starts_with("11") => Some(Market::SH),
        b'0' | b'1' | b'2' | b'3' => Some(Market::SZ),
        _ => None,
    }
}

/// 普通股票/ETF 及带类别的代码，例如 BRK.B。统一以点分隔类别。
fn us_code(s: &str) -> Option<(String, Market)> {
    let code = s.replace('-', ".");
    let base = if let Some((base, class)) = code.split_once('.') {
        if class.len() != 1 || !class.as_bytes()[0].is_ascii_uppercase() {
            return None;
        }
        base
    } else {
        &code
    };
    if !(1..=5).contains(&base.len()) || !base.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some((code, Market::US))
}

/// 股票入口严格匹配整个输入，避免把夹杂数字的无效代码误当作港股。
pub fn normalize_code(input: &str) -> Option<(String, Market)> {
    let raw = input.trim();
    let up = raw.to_ascii_uppercase();
    if let Some(ticker) = up
        .strip_prefix("US:")
        .or_else(|| up.strip_prefix("US."))
        .or_else(|| up.strip_suffix(".US"))
    {
        return us_code(ticker);
    }
    // usAAPL 兼容行情源写法。USB、USO、USMV 等本身就是美股代码。
    if let Some(ticker) = up.strip_prefix("US") {
        if (raw.starts_with("us") && raw.as_bytes().get(2).is_some_and(u8::is_ascii_uppercase))
            || up.split(['.', '-']).next()?.len() > 5
        {
            return us_code(ticker);
        }
    }
    let hk = up
        .strip_prefix("HK")
        .or_else(|| up.strip_suffix(".HK"))
        .unwrap_or(&up);
    if digits(hk) && hk.len() <= 5 {
        return Some((format!("{hk:0>5}"), Market::HK));
    }
    for (prefix, suffix, market) in [("SH", ".SH", Market::SH), ("SZ", ".SZ", Market::SZ)] {
        if let Some(code) = up.strip_prefix(prefix).or_else(|| up.strip_suffix(suffix)) {
            if digits(code) {
                return (infer_market(code) == Some(market)).then(|| (code.to_string(), market));
            }
        }
    }
    if digits(&up) {
        return infer_market(&up).map(|m| (up, m));
    }
    us_code(&up)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn market_and_currency_roundtrip() {
        for m in [Market::SH, Market::SZ, Market::HK, Market::US] {
            assert_eq!(Market::from_str(m.as_str()), Some(m));
            let c = m.currency();
            assert_eq!(c.to_string().to_lowercase().parse::<Currency>(), Ok(c));
        }
        assert_eq!(Market::SH.currency(), Market::SZ.currency());
        assert_eq!(Market::US.default_lot(), 1);
        assert_eq!(Market::US.currency().symbol(), "US$");
    }

    #[test]
    fn stock_codes_are_unambiguous_and_idempotent() {
        for (forms, code, market) in [
            (
                &["sh600519", "600519.SH", "600519"][..],
                "600519",
                Market::SH,
            ),
            (&["sz000700", "000700.sz", "000700"], "000700", Market::SZ),
            (&["hk00700", "700.HK", "00700", "700"], "00700", Market::HK),
            (
                &[
                    "aapl",
                    "usAAPL",
                    "usaapl",
                    "US.AAPL",
                    "AAPL.us",
                    " us:aapl ",
                ],
                "AAPL",
                Market::US,
            ),
            (
                &["brk-b", "BRK.B", "BRK.B.US", "US:BRK-B", "usBRK.B"],
                "BRK.B",
                Market::US,
            ),
            (&["US:V", "v", "usV"], "V", Market::US),
        ] {
            for input in forms {
                assert_eq!(
                    normalize_code(input),
                    Some((code.to_string(), market)),
                    "{input}"
                );
            }
            assert_eq!(normalize_code(code), Some((code.into(), market)));
        }
        for c in ["USB", "USO", "USMV", "USFD", "SHOP", "HKD", "GOOGL", "SPY"] {
            assert_eq!(
                normalize_code(&c.to_lowercase()),
                Some((c.to_string(), Market::US))
            );
        }
        for bad in [
            "", " ", "A12", "AAPL.HK", "hk000700", "A/B", "XX700", "X.Y.Z", "BRK.", "US:",
            "ABCDEF", "700.US", "1234567", "sh000001", "A,MSFT", "中文",
        ] {
            assert!(normalize_code(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn infer_market_stocks_and_funds() {
        for c in ["600519", "510300", "113050"] {
            assert_eq!(infer_market(c), Some(Market::SH));
        }
        for c in ["000858", "300750", "161226", "159915"] {
            assert_eq!(infer_market(c), Some(Market::SZ));
        }
        assert_eq!(infer_market("abc"), None);
    }
}
