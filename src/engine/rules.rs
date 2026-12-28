//! 市场交易规则:每手股数取整 + 费用模型。回测按标的市场选档。

use crate::data::Market;

/// 每手股数向下取整(整手撮合)。lot<=0 视为不取整。lot=100 时与旧的 (x/100)*100 逐位一致。
pub fn floor_to_lot(shares: i64, lot: i64) -> i64 {
    if lot <= 0 {
        shares
    } else {
        (shares / lot) * lot
    }
}

/// 一笔交易的费用模型。
#[derive(Clone)]
pub enum FeeModel {
    /// A股:买入 buy_rate,卖出 sell_rate + 印花税 stamp_rate(仅卖出)。
    AShare {
        buy_rate: f64,
        sell_rate: f64,
        stamp_rate: f64,
    },
    /// 港股:官方分项 + 券商佣金(可配)。买卖双向都收(含印花)。
    Hk(HkFees),
    /// 美股固定模拟档，零券商佣金。卖出费用参考 2026 年 4 月费率。
    Us,
}

/// 港股费用档(现行官方固定档 + 券商可变佣金)。费率来源 HKEX 官方费用页。
#[derive(Clone)]
pub struct HkFees {
    pub stamp_rate: f64,       // 印花税 0.1%(向上取整到整 HK$)
    pub trading_fee_rate: f64, // 联交所交易费 0.00565%
    pub sfc_rate: f64,         // 证监会交易征费 0.0027%
    pub afrc_rate: f64,        // 财汇局征费 0.00015%
    pub settlement_rate: f64,  // 结算费 0.0042%(现行,无最低/最高)
    pub settlement_min: f64,   // 0 = 不限
    pub settlement_max: f64,   // 0 = 不限
    pub commission_rate: f64,  // 券商佣金率(可配)
    pub commission_min: f64,   // 最低佣金(可配)
    pub platform_fee: f64,     // 平台费/笔(可配)
}

impl HkFees {
    /// 现行官方档 + 互联网券商(零佣金)预设。
    pub fn retail() -> HkFees {
        HkFees {
            stamp_rate: 0.001,
            trading_fee_rate: 0.0000565,
            sfc_rate: 0.000027,
            afrc_rate: 0.0000015,
            settlement_rate: 0.000042,
            settlement_min: 0.0,
            settlement_max: 0.0,
            commission_rate: 0.0,
            commission_min: 0.0,
            platform_fee: 0.0,
        }
    }

    /// 单笔(买或卖,港股对称)总费用。
    fn cost(&self, notional: f64) -> f64 {
        let stamp = (notional * self.stamp_rate).ceil(); // 印花税向上取整到整 HK$
        let trading = notional * self.trading_fee_rate;
        let sfc = notional * self.sfc_rate;
        let afrc = notional * self.afrc_rate;
        let mut settlement = notional * self.settlement_rate;
        if self.settlement_min > 0.0 {
            settlement = settlement.max(self.settlement_min);
        }
        if self.settlement_max > 0.0 {
            settlement = settlement.min(self.settlement_max);
        }
        let commission =
            (notional * self.commission_rate).max(self.commission_min) + self.platform_fee;
        stamp + trading + sfc + afrc + settlement + commission
    }

    /// 近似买入侧费率(供 max_shares 估算可买量,忽略最低收费)。
    fn approx_rate(&self) -> f64 {
        self.stamp_rate
            + self.trading_fee_rate
            + self.sfc_rate
            + self.afrc_rate
            + self.settlement_rate
            + self.commission_rate
    }
}

impl FeeModel {
    /// A股档(与旧 Fees::default() 逐位相等,保证零回归)。
    pub fn a_share() -> FeeModel {
        FeeModel::AShare {
            buy_rate: 0.0003,
            sell_rate: 0.0003,
            stamp_rate: 0.001,
        }
    }

    pub fn hk() -> FeeModel {
        FeeModel::Hk(HkFees::retail())
    }

    pub fn for_market(m: Market) -> FeeModel {
        match m {
            Market::HK => FeeModel::hk(),
            Market::SH | Market::SZ => FeeModel::a_share(),
            Market::US => FeeModel::Us,
        }
    }

    /// 买入一笔的费用(货币单位同标的)。
    pub fn buy_cost(&self, notional: f64) -> f64 {
        match self {
            FeeModel::AShare { buy_rate, .. } => notional * buy_rate,
            FeeModel::Hk(h) => h.cost(notional),
            FeeModel::Us => 0.0,
        }
    }

    /// 卖出一笔的费用。
    pub fn sell_cost(&self, notional: f64, shares: i64) -> f64 {
        match self {
            FeeModel::AShare {
                sell_rate,
                stamp_rate,
                ..
            } => notional * (sell_rate + stamp_rate),
            FeeModel::Hk(h) => h.cost(notional),
            FeeModel::Us => {
                // SEC Section 31 按金额，FINRA TAF 按卖出股数并设单笔上限。
                let sec = notional * 20.60 / 1_000_000.0;
                let taf = (shares as f64 * 0.000195).min(9.79);
                sec + taf
            }
        }
    }

    /// 单标的和组合按相同规则取整。港股印花税向上取整，按费率估算后
    /// 还需用实付金额核验，避免现金出现小额负数。
    pub fn buy_shares(&self, cash: f64, price: f64, lot: i64, requested: i64) -> i64 {
        if price <= 0.0 || cash <= 0.0 || requested <= 0 {
            return 0;
        }
        let lot = lot.max(1);
        let affordable = (cash / (price * (1.0 + self.buy_rate_approx()))) as i64;
        let mut shares = floor_to_lot(affordable.min(requested), lot);
        while shares > 0 {
            let cost = price * shares as f64;
            if cost + self.buy_cost(cost) <= cash {
                break;
            }
            shares -= lot;
        }
        shares
    }

    /// 估算可买股数用的买入侧近似费率。
    pub fn buy_rate_approx(&self) -> f64 {
        match self {
            FeeModel::AShare { buy_rate, .. } => *buy_rate,
            FeeModel::Hk(h) => h.approx_rate(),
            FeeModel::Us => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_to_lot_basic() {
        assert_eq!(floor_to_lot(1234, 100), 1200);
        assert_eq!(floor_to_lot(1234, 500), 1000);
        assert_eq!(floor_to_lot(999, 1000), 0);
        assert_eq!(floor_to_lot(1234, 0), 1234); // 不取整
    }

    #[test]
    fn a_share_fees_match_old_constants() {
        // 旧逻辑:买 cost*0.0003,卖 proceeds*(0.0003+0.001)
        let f = FeeModel::a_share();
        assert!((f.buy_cost(100_000.0) - 30.0).abs() < 1e-9);
        assert!((f.sell_cost(100_000.0, 1000) - 130.0).abs() < 1e-9);
        assert!((f.buy_rate_approx() - 0.0003).abs() < 1e-12);
    }

    #[test]
    fn us_fees_only_on_sale_and_taf_capped() {
        let f = FeeModel::for_market(Market::US);
        assert_eq!(f.buy_cost(100_000.0), 0.0);
        assert_eq!(f.buy_rate_approx(), 0.0);
        assert!((f.sell_cost(100_000.0, 1000) - 2.255).abs() < 1e-9);
        assert!((f.sell_cost(1_000_000.0, 100_000) - 30.39).abs() < 1e-9);
    }

    #[test]
    fn execution_checks_minimum_lot_and_rounded_fees() {
        let hk = FeeModel::hk();
        assert_eq!(hk.buy_shares(1000.0, 1.50, 100, 99), 0);
        assert_eq!(hk.buy_shares(1000.0, 1.50, 100, 499), 400);
        assert_eq!(hk.buy_shares(150.50, 1.50, 100, 100), 0);
        assert_eq!(hk.buy_shares(151.50, 1.50, 100, 100), 100);
        assert_eq!(FeeModel::Us.buy_shares(150.0, 150.0, 1, 1), 1);
    }

    #[test]
    fn hk_fees_charge_both_directions() {
        let f = FeeModel::hk();
        // 官方档双边合计约 0.225%(不含佣金);买卖对称
        let buy = f.buy_cost(100_000.0);
        let sell = f.sell_cost(100_000.0, 1000);
        assert!((buy - sell).abs() < 1e-9, "港股买卖费用应对称");
        assert!(buy > 100.0 && buy < 130.0, "buy={}", buy); // 约 112.5 + 印花取整
    }
}
