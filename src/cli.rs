pub mod backtest;
pub mod data;
pub mod indicator;
pub mod portfolio;
pub mod quote;
pub mod selfupdate;
pub mod strategy;

use clap::{Parser, Subcommand};

/// clap 值解析：CLI 周期字符串 -> Period（d/1m/5m/15m/30m/60m）。
fn parse_period(s: &str) -> Result<crate::data::Period, String> {
    crate::data::Period::parse(s)
        .ok_or_else(|| format!("未知周期 {}（可用 d/1m/5m/15m/30m/60m）", s))
}

/// 跟踪、持仓和回测共用同一规范代码。行情与指标另可用指数别名。
fn stock_input(input: &str) -> anyhow::Result<(String, crate::data::Market)> {
    crate::data::normalize_code(input).ok_or_else(|| {
        anyhow::anyhow!(
            "无法识别的股票代码 {}（如 600519、hk00700、AAPL、BRK.B）",
            input
        )
    })
}

#[derive(Parser)]
#[command(
    name = "stockrs",
    version,
    about = "轻量 A 股、港股、美股量化 CLI 工具",
    after_help = "上手示例\n  stockrs quote 600519 hk00700 AAPL BRK.B\n  stockrs data add 600519 hk00700 AAPL\n  stockrs strategy new my.rhai\n  stockrs backtest my.rhai --stock AAPL --benchmark sp500\n\n用 stockrs <命令> --help 查看参数。文档见 https://github.com/wnzzer/stockrs"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// 数据管理（跟踪列表、日线与分钟线）
    #[command(subcommand)]
    Data(data::DataCmd),

    /// 查询行情（美股为常规时段，可能延迟）
    #[command(
        after_help = "可混查多个市场，例如 stockrs quote 600519 700 AAPL BRK-B SPY hsi sp500。\n美股支持 AAPL、AAPL.US、US:AAPL。与指数别名重名时用 US:SH 等显式写法。\n沪深优先东财，港美股优先腾讯。--source 强制单一行情源。\n带 * 的 PE/PB 来自本地日频估值，行情可能延迟。"
    )]
    Quote {
        /// 股票、ETF 或指数（例如 600519、hk00700、AAPL、hs300、hsi、sp500）
        codes: Vec<String>,
        /// 强制指定行情源（eastmoney/tencent/xueqiu/sina），缺省为故障切换
        #[arg(long)]
        source: Option<String>,
    },

    /// 技术指标展示
    Indicator {
        /// 股票、ETF 或指数（例如 hk00700、AAPL、sh000001、sp500）
        code: String,
        /// 指标周期（默认 20）
        #[arg(long, default_value_t = 20)]
        period: usize,
    },

    /// 回测策略脚本（单标的 / 多股票组合 / 参数扫描）
    #[command(
        after_help = "示例\n  单标的    stockrs backtest strategies/sma_cross.rhai --stock 600519 --start 2023-01-01\n  港股      stockrs backtest strategies/sma_cross.rhai --stock hk00700 --benchmark hsi\n  美股      stockrs backtest strategies/sma_cross.rhai --stock AAPL --benchmark sp500\n  组合      stockrs backtest strategies/momentum_rotation.rhai --universe --currency USD\n  基准对比  stockrs backtest strategies/sma_cross.rhai --stock 600519 --benchmark hs300\n  参数扫描  stockrs backtest strategies/sma_cross_param.rhai --stock 600519 --param fast=5,10 --optimize sharpe\n\n用 stockrs strategy new my.rhai 生成策略模板。"
    )]
    Backtest {
        /// Rhai 策略脚本路径
        script: String,
        /// 单标的回测代码
        #[arg(long)]
        stock: Option<String>,
        /// 组合回测股票列表（逗号分隔或多次指定），与 --stock 互斥
        #[arg(long, value_delimiter = ',', conflicts_with = "universe")]
        stocks: Vec<String>,
        /// 组合回测使用全部已跟踪股票
        #[arg(long)]
        universe: bool,
        /// 仅使用指定币种的跟踪股票（CNY/HKD/USD）
        #[arg(long, requires = "universe")]
        currency: Option<crate::data::Currency>,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        end: Option<String>,
        #[arg(long, default_value_t = 100_000.0)]
        capital: f64,
        /// 基准指数（hs300、zz500、hsi、sp500、nasdaq、ndx、dji 等）
        #[arg(long)]
        benchmark: Option<String>,
        /// 参数扫描：key=v1,v2,...（可重复指定多个参数做网格）
        #[arg(long)]
        param: Vec<String>,
        /// 扫描排序键：return（默认）/annual/sharpe/drawdown
        #[arg(long)]
        optimize: Option<String>,
        /// K线周期：d(默认)/1m/5m/15m/30m/60m（分钟线需先 data update --period 同周期）
        #[arg(long, default_value = "d", value_parser = parse_period)]
        period: crate::data::Period,
    },

    /// 持仓管理
    #[command(subcommand)]
    Portfolio(portfolio::PortfolioCmd),

    /// 策略脚手架（生成带 ctx API 注释的模板）
    #[command(subcommand)]
    Strategy(strategy::StrategyCmd),

    /// 更新 stockrs 自身到最新版本
    #[command(name = "self-update")]
    SelfUpdate {
        /// 只检查是否有新版本，不实际更新
        #[arg(long)]
        check: bool,
    },
}

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    match cli.command {
        Commands::Data(cmd) => data::run(cmd).await,
        Commands::Quote { codes, source } => quote::run(codes, source.as_deref()).await,
        Commands::Indicator { code, period } => indicator::run(code, period).await,
        Commands::Backtest {
            script,
            stock,
            stocks,
            universe,
            currency,
            start,
            end,
            capital,
            benchmark,
            param,
            optimize,
            period,
        } => {
            backtest::run(
                script, stock, stocks, universe, currency, start, end, capital, benchmark, param,
                optimize, period,
            )
            .await
        }
        Commands::Portfolio(cmd) => portfolio::run(cmd).await,
        Commands::Strategy(cmd) => strategy::run(cmd),
        Commands::SelfUpdate { check } => selfupdate::run(check).await,
    }
}
