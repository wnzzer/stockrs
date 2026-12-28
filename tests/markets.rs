//! 从真实 CLI 入口验证代码、币种和策略引擎。Linux 上用 XDG_DATA_HOME 隔离数据库。
#![cfg(target_os = "linux")]

use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("stockrs-test-{}-{id}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let dir = Self(path.canonicalize().unwrap());
        dir.run("data list");
        assert!(dir.0.join("stockrs/stockrs.db").is_file());
        dir
    }

    fn command(&self, args: &str, success: bool) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_stockrs"))
            .current_dir(&self.0)
            .env("XDG_DATA_HOME", &self.0)
            .env("HOME", &self.0)
            .args(args.split_ascii_whitespace())
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.success(), success, "{args}\n{text}");
        text
    }

    fn run(&self, args: &str) -> String {
        self.command(args, true)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn us_cli_uses_local_data_and_isolates_the_universe() {
    let dir = Sandbox::new();
    let db = Connection::open(dir.0.join("stockrs/stockrs.db")).unwrap();
    db.execute_batch(
        "
        INSERT INTO stocks(code, name, market, added_at, lot_size) VALUES
            ('BRK.B', 'Berkshire', 'US', '2026-01-02', 1),
            ('00700', 'Tencent', 'HK', '2026-01-02', 100);
        INSERT INTO klines(code, klt, date, open, high, low, close, volume, amount) VALUES
            ('BRK.B', 'd', '2026-01-02', 100, 100, 100, 100, 10, 1000),
            ('BRK.B', 'd', '2026-01-05', 100, 101, 100, 101, 10, 1010),
            ('BRK.B', 'd', '2026-01-06', 110, 110, 110, 110, 10, 1100),
            ('index:US:.INX', 'd', '2026-01-02', 1000, 1000, 1000, 1000, 1, 0),
            ('index:US:.INX', 'd', '2026-01-05', 1000, 1010, 1000, 1010, 1, 0),
            ('index:US:.INX', 'd', '2026-01-06', 1020, 1020, 1020, 1020, 1, 0);
    ",
    )
    .unwrap();
    drop(db);
    fs::write(
        dir.0.join("single.rhai"),
        r#"
        fn on_bar(ctx) {
            if ctx.position() == 0 { ctx.buy(ctx.close, ctx.max_shares()); }
            else { ctx.sell(ctx.close, ctx.position()); }
        }
    "#,
    )
    .unwrap();
    fs::write(
        dir.0.join("portfolio.rhai"),
        r#"
        fn on_bar(ctx) {
            for code in ctx.stocks() { ctx.order_target_pct(code, 1.0); }
        }
    "#,
    )
    .unwrap();

    let info = dir.run("data info brk-b.us");
    assert!(info.contains("BRK.B") && info.contains("USD") && info.contains("每手股数：1"));
    assert!(dir.run("indicator US:BRK-B").contains("110.00"));
    let single = dir.run("backtest single.rhai --stock usBRK.B --capital 100 --benchmark sp500");
    for expected in ["标普500", "BUY  1 @ US$100.00", "SELL 1 @ US$110.00"] {
        assert!(single.contains(expected), "{expected}\n{single}");
    }
    let combo = dir.run("backtest portfolio.rhai --universe --currency usd --capital 350");
    assert!(
        combo.contains("BRK.B") && combo.contains("US$") && !combo.contains("00700"),
        "{combo}"
    );
    assert!(dir
        .command("backtest portfolio.rhai --stocks 700,BRK.B", false)
        .contains("不能混用"));
    dir.run("data remove brk-b");
    assert!(dir.run("data list").contains("00700"));
    assert!(dir
        .command("data info BRK.B", false)
        .contains("不在跟踪列表"));
}

#[test]
fn us_and_hk_cash_and_trade_history_remain_separate() {
    let dir = Sandbox::new();
    dir.run("portfolio cash 10");
    dir.run("portfolio cash 20 --currency HKD");
    dir.run("portfolio cash 30 --currency usd");
    assert!(dir.run("portfolio cash").contains("¥10.00"));
    assert!(dir
        .run("portfolio cash --currency hkd")
        .contains("HK$20.00"));
    assert!(dir
        .run("portfolio cash --currency USD")
        .contains("US$30.00"));
    dir.run("portfolio add usAAPL --price 100 --quantity 1 --date 2026-01-02");
    dir.run("portfolio sell aapl.us --price 111 --quantity 1 --date 2026-01-05");
    dir.run("portfolio add hk700 --price 100 --quantity 100 --date 2026-01-02");
    dir.run("portfolio sell 700.HK --price 102 --quantity 100 --date 2026-01-05");
    let history = dir.run("portfolio history");
    for expected in [
        "AAPL",
        "00700",
        "已实现盈亏 US$11.00",
        "已实现盈亏 HK$200.00",
    ] {
        assert!(history.contains(expected), "{expected}\n{history}");
    }
    let list = dir.run("portfolio list");
    assert!(list.contains("US$11.00") && list.contains("HK$200.00"));
    assert!(!list.contains("211.00"));
}
