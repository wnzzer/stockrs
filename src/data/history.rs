//! 构造增量更新的下载范围。先从数据库读取所需信息，网络阶段无需持有连接。
use anyhow::{ensure, Result};

use super::{source, KLine, Market, Period, Store};

pub struct History {
    code: String,
    market: Market,
    period: Period,
    range: Option<(String, String)>,
    prev_close: Option<(String, f64)>,
    previous_source: Option<String>,
}

impl History {
    pub fn load(store: &Store, code: &str, market: Market, period: Period) -> Result<Self> {
        let range = store.kline_date_range(code, period)?;
        let prev_close = if range.is_some() && market == Market::US && period == Period::Day {
            store.previous_daily_close(code)?
        } else {
            None
        };
        Ok(Self {
            code: code.to_string(),
            market,
            period,
            range,
            prev_close,
            previous_source: store.kline_source(code, period)?,
        })
    }

    fn begin(&self) -> String {
        self.prev_close
            .as_ref()
            .map(|(d, _)| d)
            .or_else(|| self.range.as_ref().map(|(_, d)| d))
            .and_then(|d| d.get(..10))
            .map(|s| s.replace('-', ""))
            .unwrap_or_else(|| "0".into())
    }

    fn needs_refresh(&self, bars: &[KLine], src: &str) -> bool {
        if self.market != Market::US || self.period != Period::Day || self.range.is_none() {
            return false;
        }
        // 分红、拆股会改变历史前复权价格。不同供应商的复权算法也可能不同。
        if self.previous_source.as_deref() != Some(src) {
            return true;
        }
        self.prev_close.as_ref().is_some_and(|(date, close)| {
            bars.iter()
                .find(|b| &b.date == date)
                .is_none_or(|k| (k.close - close).abs() > close.abs() * 1e-5)
        })
    }

    fn check_coverage(&self, bars: &[KLine]) -> Result<()> {
        if let Some((first, last)) = &self.range {
            ensure!(
                bars.first().is_some_and(|b| b.date <= *first)
                    && bars.last().is_some_and(|b| b.date >= *last),
                "{} 复权或来源发生变化，但新数据未覆盖原区间 {first} ~ {last}，保留原日K",
                self.code
            );
        }
        Ok(())
    }

    pub async fn download(&self, full: bool) -> Result<source::KlineBatch> {
        let beg = if full { "0".to_string() } else { self.begin() };
        let fetch =
            |start| source::fetch_klines(&self.code, self.market, self.period, start, "20500101");
        let mut data = fetch(&beg).await?;
        if self.needs_refresh(&data.bars, data.source) {
            if !full {
                data = fetch("0").await?;
            }
            self.check_coverage(&data.bars)?;
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(date: &str, price: f64) -> KLine {
        KLine {
            code: "AAPL".into(),
            date: date.into(),
            open: price,
            high: price,
            low: price,
            close: price,
            volume: 50.0,
            amount: 0.0,
            turnover: None,
        }
    }

    #[test]
    fn adjustment_and_fallback_require_full_coverage() {
        let mut db = Store::open(":memory:".into()).unwrap();
        let bars = [
            bar("2024-05-01", 100.0),
            bar("2024-05-02", 101.0),
            bar("2024-05-03", 102.0),
        ];
        db.upsert_klines(&bars, Period::Day, "yahoo").unwrap();
        let h = History::load(&db, "AAPL", Market::US, Period::Day).unwrap();
        assert_eq!(h.begin(), "20240502");
        assert!(!h.needs_refresh(&bars[1..], "yahoo"));
        // 最后一根可能是未完成的日K，只修订它不必全量拉取。
        assert!(!h.needs_refresh(&[bars[1].clone(), bar("2024-05-03", 105.0)], "yahoo"));
        assert!(h.needs_refresh(&[bar("2024-05-02", 50.5)], "yahoo"));
        assert!(h.needs_refresh(&bars, "tencent"));
        assert!(h.check_coverage(&bars[1..]).is_err());
        assert!(h.check_coverage(&bars[..2]).is_err());
        assert!(h.check_coverage(&bars).is_ok());

        // 首尾完整但中间缺一天的全量刷新，也不能留下那一天的旧复权价格。
        let with_hole = [bar("2024-05-01", 50.0), bar("2024-05-03", 51.0)];
        let stock = crate::data::Stock {
            code: "AAPL".into(),
            name: "Apple".into(),
            market: Market::US,
            added_at: "2024-05-03".into(),
            lot_size: 1,
        };
        let err = db
            .add_stock(&stock, &with_hole, Period::Day, "tencent")
            .unwrap_err();
        assert!(db.get_stock("AAPL").unwrap().is_none());
        assert!(err.to_string().contains("2024-05-02"));
        let original = db.get_klines("AAPL", Period::Day, None, None).unwrap();
        assert_eq!(original[0].close, 100.0);
        assert_eq!(original[2].close, 102.0);
        assert_eq!(
            db.kline_source("AAPL", Period::Day).unwrap().as_deref(),
            Some("yahoo")
        );
    }

    #[test]
    fn intraday_boundary_uses_whole_final_day() {
        let mut db = Store::open(":memory:".into()).unwrap();
        let bars = [
            bar("2024-05-01 15:55", 100.0),
            bar("2024-05-02 09:30", 101.0),
            bar("2024-05-02 15:55", 102.0),
        ];
        db.upsert_klines(&bars, Period::Min5, "yahoo").unwrap();
        let h = History::load(&db, "AAPL", Market::US, Period::Min5).unwrap();
        assert_eq!(h.begin(), "20240502");
        let date = Some("2024-05-02");
        assert_eq!(
            db.get_klines("AAPL", Period::Min5, date, date)
                .unwrap()
                .len(),
            2
        );
        assert!(db
            .get_klines("AAPL", Period::Day, None, None)
            .unwrap()
            .is_empty());
        assert!(db.kline_source("AAPL", Period::Day).unwrap().is_none());
    }
}
