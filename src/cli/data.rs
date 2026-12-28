use std::sync::Arc;

use anyhow::{anyhow, Result};
use clap::Subcommand;
use comfy_table::Table;
use tokio::sync::Semaphore;

use super::{parse_period, stock_input};
use crate::data::source;
use crate::data::Store;
use crate::data::{history::History, Market, Period, Stock};

/// data update 的并发上限，礼貌爬取、避免把接口打挂。
const UPDATE_CONCURRENCY: usize = 4;

#[derive(Subcommand)]
pub enum DataCmd {
    /// 添加跟踪并下载行情（如 600519 hk00700 AAPL BRK.B SPY）
    Add {
        codes: Vec<String>,
        /// K线周期：d(默认)/1m/5m/15m/30m/60m
        #[arg(long, default_value = "d", value_parser = parse_period)]
        period: Period,
    },
    /// 从跟踪列表移除
    Remove { code: String },
    /// 增量更新K线数据（不带参数则更新全部）
    Update {
        codes: Vec<String>,
        /// K线周期：d(默认)/1m/5m/15m/30m/60m
        #[arg(long, default_value = "d", value_parser = parse_period)]
        period: Period,
    },
    /// 查看已跟踪的股票列表
    List,
    /// 查看某只股票的数据范围和条数
    Info {
        code: String,
        /// K线周期：d(默认)/1m/5m/15m/30m/60m
        #[arg(long, default_value = "d", value_parser = parse_period)]
        period: Period,
    },
}

pub async fn run(cmd: DataCmd) -> Result<()> {
    let mut store = Store::open_default()?;
    match cmd {
        DataCmd::Add { codes, period } => add(&mut store, codes, period).await,
        DataCmd::Remove { code } => remove(&mut store, &stock_input(&code)?.0),
        DataCmd::Update { codes, period } => update(&mut store, codes, period).await,
        DataCmd::List => list(&store),
        DataCmd::Info { code, period } => info(&store, &stock_input(&code)?.0, period),
    }
}

async fn add(store: &mut Store, codes: Vec<String>, period: Period) -> Result<()> {
    if codes.is_empty() {
        return Err(anyhow!("请提供至少一个股票代码"));
    }
    let mut seen = std::collections::HashSet::new();
    let inputs: Vec<_> = codes
        .iter()
        .map(|s| stock_input(s))
        .collect::<Result<_>>()?;
    for (code, market) in inputs {
        if !seen.insert(code.clone()) {
            continue;
        }
        let source::KlineBatch {
            name,
            bars: klines,
            source: src,
        } = History::load(store, &code, market, period)?
            .download(true)
            .await?;
        // 腾讯/新浪日K不返回名称，回退用批量行情接口补名，避免名称落成代码
        let name = if name.is_empty() {
            resolve_name(&code, market).await
        } else {
            name
        };
        // 港股重复添加时，F10 暂不可用也保留此前查询到的手数。
        let lot_size = if market == Market::HK {
            match crate::data::hk::fetch_lot_size(&code).await {
                Ok(Some(l)) if l > 0 => l,
                _ => {
                    let fallback = store
                        .get_stock(&code)?
                        .map(|s| s.lot_size)
                        .unwrap_or_else(|| market.default_lot());
                    eprintln!("  {code} 每手股数获取失败，暂按 {fallback} 股");
                    fallback
                }
            }
        } else {
            market.default_lot()
        };
        let stock = Stock {
            code: code.clone(),
            name,
            market,
            added_at: crate::utils::date::today(market.currency()),
            lot_size,
        };
        let n = store.add_stock(&stock, &klines, period, src)?;
        let lot_note = format!("，{}，每手 {} 股", market.currency(), lot_size);
        println!(
            "已添加 {} {}，写入 {} 条{}（来源 {}）{}",
            stock.code,
            stock.name,
            n,
            period.label(),
            src,
            lot_note
        );
        // 基本面为日频估值,仅日线抓取;分钟线跳过。失败仅告警,不影响已写入的 K 线。
        if !period.is_intraday() {
            match crate::data::fundamental::fetch(&code, market, None).await {
                Ok(f) if !f.is_empty() => {
                    let c = store.upsert_fundamentals(&f)?;
                    println!("  基本面 {} 条", c);
                }
                Ok(_) => {}
                Err(e) => eprintln!("  {} 基本面获取失败：{}", code, e),
            }
        }
    }
    Ok(())
}

/// 用行情接口取股票/基金名称，失败则回退成代码本身。
async fn resolve_name(code: &str, market: crate::data::Market) -> String {
    match source::fetch_quotes(&[(code.to_string(), market)]).await {
        Ok((qs, _)) if qs.first().is_some_and(|(q, _)| !q.name.is_empty()) => {
            qs.into_iter().next().unwrap().0.name
        }
        _ => code.to_string(),
    }
}

fn remove(store: &mut Store, code: &str) -> Result<()> {
    if store.remove_stock(code)? {
        println!("已移除 {}", code);
    } else {
        println!("{} 不在跟踪列表中", code);
    }
    Ok(())
}

async fn update(store: &mut Store, codes: Vec<String>, period: Period) -> Result<()> {
    let targets: Vec<Stock> = if codes.is_empty() {
        store.list_stocks()?
    } else {
        let mut targets = Vec::new();
        for input in codes {
            let (code, _) = stock_input(&input)?;
            let stock = store
                .get_stock(&code)?
                .ok_or_else(|| anyhow!("{code} 不在跟踪列表中，请先 data add {code}"))?;
            if !targets.iter().any(|s: &Stock| s.code == code) {
                targets.push(stock);
            }
        }
        targets
    };
    if targets.is_empty() {
        println!("没有需要更新的股票，请先 data add");
        return Ok(());
    }
    // 计算每只股票的增量起点（读库，串行且廉价）
    let mut jobs = Vec::with_capacity(targets.len());
    for stock in targets {
        let history = History::load(store, &stock.code, stock.market, period)?;
        // 基本面增量起点(YYYY-MM-DD);None 则全量。仅日线更新时抓取。
        let fund_since = if period.is_intraday() {
            None
        } else {
            store.latest_fundamental_date(&stock.code)?
        };
        jobs.push((stock, history, fund_since));
    }

    // 有界并发拉取网络数据：Semaphore 限并发 + 抖动打散 + 指数退避重试。
    // 只并行网络 IO，SQLite 写入仍在主任务串行完成（rusqlite 连接非线程安全）。
    let sem = Arc::new(Semaphore::new(UPDATE_CONCURRENCY));
    let mut handles = Vec::with_capacity(jobs.len());
    for (stock, history, fund_since) in jobs {
        let sem = sem.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(source::jitter_ms(400))).await;
            let fetched = source::with_retry(3, || history.download(false)).await;
            // 分钟线不涉及基本面。
            let funda = if period.is_intraday() {
                Ok(Vec::new())
            } else {
                source::with_retry(3, || {
                    crate::data::fundamental::fetch(
                        &stock.code,
                        stock.market,
                        fund_since.as_deref(),
                    )
                })
                .await
            };
            (stock, fetched, funda)
        }));
    }

    let mut failed = Vec::new();
    for handle in handles {
        let (stock, fetched, funda) = handle.await?;
        match fetched {
            Ok(batch) => match store.upsert_klines(&batch.bars, period, batch.source) {
                Ok(n) => println!(
                    "{} {} 更新 {} 条{}（来源 {}）",
                    stock.code,
                    stock.name,
                    n,
                    period.label(),
                    batch.source
                ),
                Err(e) => {
                    eprintln!("{} {} 写入失败：{}", stock.code, stock.name, e);
                    failed.push(stock.code.clone());
                }
            },
            Err(e) => {
                // 已有历史数据时,增量拉不到新数据(某些源对已是最新的区间返回空,
                // 叠加另一源临时网络问题)属常见且无害,不当作失败告警。
                if stock.market != Market::US && store.kline_count(&stock.code, period)? > 0 {
                    println!(
                        "{} {} 无新数据（已是最新或数据源暂不可用）",
                        stock.code, stock.name
                    );
                } else {
                    eprintln!("{} {} 更新失败：{}", stock.code, stock.name, e);
                    failed.push(stock.code.clone());
                }
            }
        }
        // 基本面失败不阻断 K 线结果。
        match funda {
            Ok(f) if !f.is_empty() => {
                let c = store.upsert_fundamentals(&f)?;
                println!("  {} 基本面更新 {} 条", stock.code, c);
            }
            Ok(_) => {}
            Err(e) => eprintln!("  {} 基本面更新失败：{}", stock.code, e),
        }
    }
    anyhow::ensure!(failed.is_empty(), "K线更新失败，{}", failed.join(", "));
    Ok(())
}

fn list(store: &Store) -> Result<()> {
    let stocks = store.list_stocks()?;
    if stocks.is_empty() {
        println!("跟踪列表为空");
        return Ok(());
    }
    let mut table = Table::new();
    table.set_header(vec![
        "代码",
        "名称",
        "市场",
        "币种",
        "每手股数",
        "K线数",
        "添加时间",
    ]);
    for s in stocks {
        let count = store.kline_count(&s.code, Period::Day)?;
        table.add_row(vec![
            s.code.clone(),
            s.name,
            s.market.as_str().to_string(),
            s.market.currency().to_string(),
            s.lot_size.to_string(),
            count.to_string(),
            s.added_at,
        ]);
    }
    println!("{table}");
    Ok(())
}

fn info(store: &Store, code: &str, period: Period) -> Result<()> {
    let stock = store
        .get_stock(code)?
        .ok_or_else(|| anyhow!("{} 不在跟踪列表中", code))?;
    let count = store.kline_count(code, period)?;
    println!("代码：{}", stock.code);
    println!("名称：{}", stock.name);
    println!("市场：{}", stock.market.as_str());
    println!("币种：{}", stock.market.currency());
    println!("每手股数：{}", stock.lot_size);
    println!("周期：{}", period.label());
    println!("K线条数：{}", count);
    if let Some(src) = store.kline_source(code, period)? {
        println!("最近数据源：{src}");
    }
    match store.kline_date_range(code, period)? {
        Some((a, b)) => println!("数据范围：{} ~ {}", a, b),
        None => println!("数据范围：（无数据）"),
    }
    Ok(())
}
