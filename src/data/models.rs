use super::Market;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Stock {
    pub code: String,
    pub name: String,
    pub market: Market,
    pub added_at: String,
    /// 每手股数（A 股 100、港股逐股查询、美股 1）。
    pub lot_size: i64,
}

/// K线周期。日线与分钟线共用同一套存储/回测管线,差异由本枚举收口:
/// 各数据源的接口参数、DB 主键分区、年化因子都从这里取,不散落魔法值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Period {
    #[default]
    Day,
    Min1,
    Min5,
    Min15,
    Min30,
    Min60,
}

impl Period {
    /// 解析 CLI 输入。接受 d/1m/5m/15m/30m/60m 及常见别名。
    pub fn parse(s: &str) -> Option<Period> {
        match s.trim().to_ascii_lowercase().as_str() {
            "d" | "day" | "1d" | "daily" | "day1" => Some(Period::Day),
            "1m" | "1" | "m1" | "min1" => Some(Period::Min1),
            "5m" | "5" | "m5" | "min5" => Some(Period::Min5),
            "15m" | "15" | "m15" | "min15" => Some(Period::Min15),
            "30m" | "30" | "m30" | "min30" => Some(Period::Min30),
            "60m" | "60" | "m60" | "min60" | "1h" | "h1" => Some(Period::Min60),
            _ => None,
        }
    }

    /// DB 存储标签,也是 klines 主键的分区维度。
    pub fn tag(&self) -> &'static str {
        match self {
            Period::Day => "d",
            Period::Min1 => "m1",
            Period::Min5 => "m5",
            Period::Min15 => "m15",
            Period::Min30 => "m30",
            Period::Min60 => "m60",
        }
    }

    /// 人类可读标签(报告/日志)。
    pub fn label(&self) -> &'static str {
        match self {
            Period::Day => "日K",
            Period::Min1 => "1分",
            Period::Min5 => "5分",
            Period::Min15 => "15分",
            Period::Min30 => "30分",
            Period::Min60 => "60分",
        }
    }

    pub fn is_intraday(&self) -> bool {
        !matches!(self, Period::Day)
    }

    /// 东财 kline 接口的 klt 参数。
    pub fn eastmoney_klt(&self) -> &'static str {
        match self {
            Period::Day => "101",
            Period::Min1 => "1",
            Period::Min5 => "5",
            Period::Min15 => "15",
            Period::Min30 => "30",
            Period::Min60 => "60",
        }
    }

    /// 新浪 getKLineData 的 scale 参数(分钟数;日线用 240)。
    pub fn sina_scale(&self) -> &'static str {
        match self {
            Period::Day => "240",
            Period::Min1 => "1",
            Period::Min5 => "5",
            Period::Min15 => "15",
            Period::Min30 => "30",
            Period::Min60 => "60",
        }
    }

    /// 雪球 kline 接口的 period 参数。
    pub fn xueqiu_period(&self) -> &'static str {
        match self {
            Period::Day => "day",
            Period::Min1 => "1m",
            Period::Min5 => "5m",
            Period::Min15 => "15m",
            Period::Min30 => "30m",
            Period::Min60 => "60m",
        }
    }

    /// 常规交易时段的正常交易日估算。美国 60 分线最后半小时单独形成一根。
    pub fn bars_per_year(self, market: Market) -> f64 {
        if self == Self::Day {
            return 252.0;
        }
        252.0 * market.session_minutes().div_ceil(self.minutes()) as f64
    }

    pub fn minutes(self) -> u32 {
        match self {
            Self::Day => 1440,
            Self::Min1 => 1,
            Self::Min5 => 5,
            Self::Min15 => 15,
            Self::Min30 => 30,
            Self::Min60 => 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KLine {
    pub code: String,
    pub date: String,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub amount: f64,
    pub turnover: Option<f64>,
}

/// 单日基本面估值。字段可为 None:亏损股 PE 为负(仍是 Some),
/// 真正缺失/无数据时为 None——不要用 0.0 代替 None。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fundamental {
    pub code: String,
    pub date: String, // YYYY-MM-DD
    pub pe_ttm: Option<f64>,
    pub pb_mrq: Option<f64>,
    pub ps_ttm: Option<f64>,
    pub total_mv: Option<f64>, // 总市值（标的币种）
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Quote {
    pub market: Market,
    /// 行情源标注的交易所本地时间 YYYY-MM-DD HH:MM，未知时不使用请求时间冒充。
    pub as_of: Option<String>,
    pub code: String,
    pub name: String,
    pub price: f64,
    pub change: f64,
    pub change_pct: f64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub prev_close: f64,
    pub volume: f64,
    pub amount: f64,
    pub turnover: Option<f64>,
    /// 市盈率(动/TTM)、市净率;各数据源按可用字段提供。
    pub pe: Option<f64>,
    pub pb: Option<f64>,
}

impl Quote {
    pub fn trading_day(&self) -> Option<&str> {
        self.as_of.as_deref()?.get(..10)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub id: i64,
    pub code: String,
    pub price: f64,
    pub quantity: i64,
    pub date: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trade {
    pub id: i64,
    pub code: String,
    pub action: String, // "buy" / "sell"
    pub price: f64,
    pub quantity: i64,
    pub date: String,
    pub note: Option<String>,
    /// 卖出结算成本(被卖股份的 FIFO 原始成本均价);买入为 None。
    pub cost_basis: Option<f64>,
    /// 卖出的已实现盈亏(不含手续费);买入为 None。
    pub pnl: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_parse_aliases_and_tags() {
        assert_eq!(Period::parse("d"), Some(Period::Day));
        assert_eq!(Period::parse("daily"), Some(Period::Day));
        assert_eq!(Period::parse("5m"), Some(Period::Min5));
        assert_eq!(Period::parse("m5"), Some(Period::Min5));
        assert_eq!(Period::parse("60m"), Some(Period::Min60));
        assert_eq!(Period::parse("1h"), Some(Period::Min60));
        assert_eq!(Period::parse("xyz"), None);
        // tag() 必须能被 parse() 往返,报错信息里用 tag() 提示才成立。
        for p in [
            Period::Day,
            Period::Min1,
            Period::Min5,
            Period::Min15,
            Period::Min30,
            Period::Min60,
        ] {
            assert_eq!(Period::parse(p.tag()), Some(p));
        }
    }

    #[test]
    fn period_bars_per_year() {
        assert_eq!(Period::Day.bars_per_year(Market::SH), 252.0);
        // 5分钟:252 交易日 × (240/5) 根 = 12096
        assert_eq!(Period::Min5.bars_per_year(Market::SH), 252.0 * 48.0);
        assert_eq!(Period::Min60.bars_per_year(Market::SH), 252.0 * 4.0);
        assert!(Period::Min1.bars_per_year(Market::SH) > Period::Day.bars_per_year(Market::SH));
    }

    #[test]
    fn foreign_sessions() {
        assert_eq!(Period::Day.bars_per_year(Market::US), 252.0);
        assert_eq!(Period::Min5.bars_per_year(Market::US), 252.0 * 78.0);
        assert_eq!(Period::Min60.bars_per_year(Market::US), 252.0 * 7.0);
        assert_eq!(Period::Min5.bars_per_year(Market::HK), 252.0 * 66.0);
    }
}
