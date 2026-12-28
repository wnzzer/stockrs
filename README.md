# stockrs

轻量级 A 股、港股与美股量化 CLI 工具，纯 Rust 编写，编译为单二进制，下载即用。

数据获取与维护由工具本身完成，用户只需编写 [Rhai](https://rhai.rs) 策略脚本，CLI 负责确定性的回测执行与结果输出。

> **核心理念：** 逻辑在代码里，不在 LLM 里。所有计算、回测、信号判断都是确定性的，同样的输入永远产生同样的输出。

## 特性

- 📊 行情与 K 线按市场、周期选择可用数据源，默认无需 API Key
- 💾 SQLite 单文件存储，零部署
- 📈 内置技术指标：MA / EMA / RSI / MACD / KDJ / BOLL，量价 API（量比 / 成交量均线）
- ⏱️ 多周期：日线与 1/5/15/30/60 分钟线共用同一回测管线，年化因子按周期自适应
- 💹 基本面数据：历史日度 PE / PB / PS / 总市值，支持技术面 + 基本面双重验证回测
- 🇭🇰 港股支持逐股每手股数、港币费用模型与恒生指数基准
- 🇺🇸 美股支持股票、ETF、类别股、常规时段分钟线与美元回测，可对比标普 500 等指数
- 🧪 Rhai 策略脚本在每根 K 线收盘时计算信号，下一根开盘成交
- 💰 手续费/印花税建模，输出收益、回撤、夏普、胜率等绩效指标
- 📁 持仓管理与分币种盈亏汇总

## 安装

```bash
cargo install --path .
# 或
cargo build --release   # 产物在 target/release/stockrs
```

## 快速开始

```bash
# 1. 添加并下载股票日K数据
stockrs data add 000858 600519 hk00700 AAPL MSFT

# 2. 查看跟踪列表与数据范围
stockrs data list
stockrs data info 000858

# 3. 实时行情
stockrs quote 000858 hk00700 AAPL BRK.B SPY
stockrs quote sh000001 上证指数 hs300   # 指数:交易所前缀 / 中文名 / 别名

# 4. 技术指标
stockrs indicator AAPL --period 20
stockrs indicator sh000001              # 指数指标(无需 data add,在线取数)

# 5. 回测策略
stockrs backtest strategies/sma_cross.rhai --stock AAPL --start 2025-01-01 --benchmark sp500

# 6. 持仓管理
stockrs portfolio add 000858 --price 120 --quantity 500
stockrs portfolio sell 000858 --price 135 --quantity 200   # 减仓,记录已实现盈亏
stockrs portfolio cash 5163                                 # 设置现金(计入总资产)
stockrs portfolio list                                     # 仪表盘:今日/累计/已实现/总资产
stockrs portfolio list --cost-mode diluted                 # 摊薄成本口径(已实现折入成本,对齐东财)
stockrs portfolio stats --all                              # 全部持仓收益分析 + 基准对比
```

## 命令一览

| 命令 | 说明 |
| --- | --- |
| `data add <code...> [--period 5m]` | 添加股票并下载K线（`--period` 支持 d/1m/5m/15m/30m/60m） |
| `data update [code...] [--period 5m]` | 增量更新K线（缺省更新全部日K） |
| `data remove <code>` | 移除跟踪 |
| `data list` / `data info <code> [--period 5m]` | 查看列表 / 单只数据信息 |
| `quote <code...> [--source tencent]` | 跨市场行情，标明市场、币种、来源和当地时间 |
| `indicator <code> [--period N]` | 最新技术指标 |
| `backtest <script> --stock <code> [--start --end --capital] [--period 5m]` | 单标的回测 |
| `backtest <script> --stocks a,b,c` / `--universe [--currency USD]` | 同一币种的多股票组合回测 |
| `backtest <script> ... --benchmark hs300` | 叠加基准对比（收益/超额/Alpha/Beta） |
| `backtest <script> ... --param k=v1,v2 [--optimize sharpe]` | 参数扫描（网格寻优） |
| `strategy new <file>` | 生成带完整 ctx API 注释的策略模板（脚手架） |
| `portfolio add/remove/history` | 持仓管理（`remove` 仅纠正误录，不记账） |
| `portfolio list [--cost-mode buy\|diluted]` | 账户仪表盘：持仓（按代码聚合）+ 今日涨跌/今日盈亏 + 每股已实现/总盈亏 + 已清仓品种 + 今日/累计/已实现/总资产一屏汇总。`--cost-mode diluted` 切摊薄成本口径（已实现折入成本，对齐东财） |
| `portfolio sell <code> --price --quantity [--date --note]` | 卖出/减仓，记录已实现盈亏（多批建仓按先进先出 FIFO 计成本） |
| `portfolio cash [金额] [--currency CNY\|HKD\|USD]` | 按币种设置或查看余额，默认 CNY。手动维护，计入对应币种总资产 |
| `portfolio stats [code] [--all] [--benchmark hs300]` | 持仓收益分析（曲线/回撤/日均/基准对比）；省略代码或 `--all` 分析全部 |
| `self-update [--check]` | 更新 stockrs 自身到最新版本 |

> **指数代码说明**：指数与同码股票靠 6 位数字无法区分（`000001` 既是上证指数
> `1.000001`、也是平安银行 `0.000001`）。`quote` / `indicator` 里裸 `000001` 一律按**股票**
> 解析（＝平安银行）；要查指数请用**交易所前缀** `sh000001` / `sz399001`，或**别名/中文名**
> `上证指数` `sh` `hs300` `zz500` `cyb` `kc50` 等。`indicator` 查指数会在线取数、无需先 `data add`。

## 市场和代码

| 市场 | CLI 输入示例 | 存储及组合脚本使用的代码 | 计价 | 默认交易单位 |
| --- | --- | --- | --- | --- |
| 沪深 | `600519`、`sh600519`、`000858.SZ` | 6 位数字 | CNY | 100 股 |
| 香港 | `700`、`00700`、`hk00700`、`700.HK` | `00700` | HKD | 逐股查询 |
| 美国 | `AAPL`、`aapl`、`AAPL.US`、`US:AAPL`、`usAAPL` | `AAPL` | USD | 1 股 |
| 美国类别股 | `BRK.B`、`BRK-B`、`BRK.B.US` | `BRK.B` | USD | 1 股 |

普通美股代码支持 1 到 5 个英文字母及可选的一位类别后缀。可直接使用 `SPY`、`QQQ` 等 ETF。短代码如 `USB`、`USO`、`SHOP` 保留完整拼写。与指数别名重名时，`quote` 和 `indicator` 用 `US:SH` 或 `SH.US` 明确指定美股。

### 美股使用示例

```bash
stockrs quote AAPL BABA BRK.B SPY hk00700 600519
stockrs data add AAPL MSFT BRK-B SPY
stockrs data info aapl.us
stockrs data update US:AAPL
stockrs indicator AAPL
stockrs backtest strategies/sma_cross.rhai --stock AAPL --capital 10000 --benchmark sp500
stockrs backtest strategies/momentum_rotation.rhai --stocks AAPL,MSFT,BRK.B
stockrs backtest strategies/momentum_rotation.rhai --universe --currency USD
stockrs data update --period 5m AAPL
stockrs backtest strategies/vol_breakout.rhai --stock AAPL --period 5m
```

- 美股采用常规时段报价，可能延迟。盘前盘后不参与行情和回测。行情表显示数据源标注的市场当地时间，缺失时显示 `--`。美股分钟线按纽约时间记录，逐日处理夏令时和提前收市。
- 美股日线用 Yahoo 的复权收盘价与收盘价之比同步调整开、高、低、收。腾讯备用源使用其前复权日线。分钟线使用上游常规时段价格，不套用日线的分红复权因子。
- 美股日线增量更新会复查倒数第二根日线。复权变化或切源时重新拉取历史。如新数据缺少原有交易日，保留旧日线并提示错误。

### 多币种账户

```bash
stockrs portfolio add AAPL --price 185 --quantity 3
stockrs portfolio sell aapl.us --price 190 --quantity 1
stockrs portfolio cash 1000 --currency USD
stockrs portfolio cash 2000 --currency HKD
stockrs portfolio list
stockrs portfolio stats AAPL
```

- 跟踪列表、行情、持仓可以混合市场。持仓市值、浮动盈亏、已实现盈亏、已清仓品种和现金按币种分别汇总，不进行汇率换算。旧现金余额继续归 CNY。
- 持仓日期默认用交易所当地日期。仪表盘按各币种最近的行情日计算当日盈亏，较早的停牌报价仅计入市值。持仓账本按 FIFO 计算实际录入交易的盈亏，不自动扣回测模拟费用或调整现金。
- 组合回测共享一个现金账户，只允许一个币种。沪深可以同组。混合跟踪列表可使用 `--universe --currency CNY`、`HKD` 或 `USD` 分开跑。

## 策略脚本

策略是一个 `.rhai` 文件，定义 `on_bar(ctx)`，每根 K 线调用一次。最快上手是让工具生成模板——
里面内联了完整 ctx API 注释和一个可直接跑的示例：

```bash
stockrs strategy new my.rhai
stockrs backtest my.rhai --stock 600519 --start 2023-01-01
```

```javascript
let name = "SMA Cross";

fn on_bar(ctx) {
    let ma5 = ctx.sma(5);
    let ma20 = ctx.sma(20);
    let prev_ma5 = ctx.sma_at(5, 1);
    let prev_ma20 = ctx.sma_at(20, 1);

    if prev_ma5 < prev_ma20 && ma5 > ma20 {
        ctx.buy(ctx.close, ctx.max_shares());   // 金叉买入
    }
    if prev_ma5 > prev_ma20 && ma5 < ma20 {
        ctx.sell(ctx.close, ctx.position());     // 死叉卖出
    }
}
```

### ctx API

| 分类 | 方法 |
| --- | --- |
| 行情 | `ctx.open` `ctx.high` `ctx.low` `ctx.close` `ctx.volume` `ctx.date` |
| 历史 | `ctx.close_at(n)` `ctx.volume_at(n)` `ctx.sma_at(period, n)` |
| 量能 | `ctx.vma(p)`（成交量均线） `ctx.volume_ratio(p)`（量比＝当前量/p 日均量，>1 放量） |
| 指标 | `ctx.sma(p)` `ctx.ema(p)` `ctx.rsi(p)` `ctx.macd(f,s,sig)` `ctx.kdj(p)` `ctx.boll(p,mult)` |
| 账户 | `ctx.position()` `ctx.cash()` `ctx.total_value()` `ctx.max_shares()` |
| 基本面 | `ctx.pe` `ctx.pb` `ctx.ps` `ctx.mktcap`（按 bar 对齐，无数据 NaN） |
| 状态 | `ctx.set(key, v)` `ctx.get(key, default)` `ctx.has(key)`（跨 bar 持久，用于止盈止损等；Rhai 函数访问不了脚本全局变量） |
| 交易 | `ctx.buy(price, shares)` `ctx.sell(price, shares)` |

`macd` / `kdj` / `boll` 返回长度为 3 的数组。指标数据不足时返回 `NaN`，脚本可用 `x != x` 判断。

## 分钟线回测

日线与分钟线共用同一套数据/回测管线，差异仅由 `--period` 一个参数收口，可选
`d`（默认）`1m` `5m` `15m` `30m` `60m`。同一只股票的不同周期各自独立存储，互不覆盖。

```bash
stockrs data update --period 5m 600519          # 先拉 5 分钟线
stockrs data info 600519 --period 5m            # 查看 5 分钟线数据范围
stockrs backtest strategies/vol_breakout.rhai --stock 600519 --period 5m
```

- **量价策略**：分钟线配合 `ctx.volume_ratio(p)` / `ctx.vma(p)` 判断放量/缩量、尾盘承接。
- **年化自适应**按每年 252 个交易日估算。沪深、[香港](https://www.hkex.com.hk/Services/Trading-hours-and-Severe-Weather-Arrangements/Trading-Hours/Securities-Market?sc_lang=en)、[美国](https://www.nyse.com/trade/hours-calendars)的常规时段分别按 240、330、390 分钟折算，不足整周期的尾段计一根。
- **数据窗口**取决于数据源。Yahoo 1 分线请求最近 5 个交易日，5/15/30/60 分线请求近 1 个月，使用时段起点标记。遇到上游价格为空的记录会提示并跳过，不补零。持续更新能在本地积累更长历史。
- 回测前需先 `data update --period <同周期>` 拉取对应数据，否则提示数据不足。

## 组合回测

多股票组合回测中，`on_bar(ctx)` 在每根 K 线结束时调用一次，一次能看到整个股票池，
适合横截面选股与再平衡。行情/指标/交易方法都带一个 `code` 参数：

```bash
# 显式股票池
stockrs backtest strategies/momentum_rotation.rhai --stocks 600519,000858,300750
# 用全部已跟踪股票作为股票池
stockrs backtest strategies/momentum_rotation.rhai --universe --currency CNY
```

组合 ctx API：

| 分类 | 方法 |
| --- | --- |
| 选股 | `ctx.stocks()` 当日活跃代码 · `ctx.universe()` 全部 · `ctx.rank(lookback)` 按动量降序 |
| 行情 | `ctx.close(code)` `ctx.open/high/low/volume(code)` `ctx.close_at(code, n)` |
| 指标 | `ctx.sma(code, p)` `ctx.ema/rsi(code, p)` `ctx.macd(code,f,s,sig)` `ctx.kdj(code,p)` `ctx.boll(code,p,mult)` |
| 账户 | `ctx.position(code)` `ctx.avg_cost(code)` `ctx.cash()` `ctx.total_value()` `ctx.max_shares(code)` |
| 基本面 | `ctx.pe(code)` `ctx.pb(code)` `ctx.ps(code)` `ctx.mktcap(code)` |
| 状态 | `ctx.set(key, v)` `ctx.get(key, default)` `ctx.has(key)`（跨 bar 持久；组合可用 `"entry:"+code` 按股 key） |
| 交易 | `ctx.buy(code, shares)` `ctx.sell(code, shares)` `ctx.order_target_pct(code, pct)` 再平衡到目标权重 |

日期轴取股票池的**并集**，某股停牌当日按最近收盘估值；`rank` 只对当日活跃、
数据充足的股票排序（数据不足者剔除）。同一交易日的订单**先卖后买**，卖出回笼现金可供买入。

> 注意 rhai 区分整数与浮点：`order_target_pct` / `boll` 的浮点参数在脚本里要写小数
> （`0.5`、`2.0`），周期类参数写整数。

## 基本面数据（PE/PB）

`data add` 和 `data update` 下载日线时也会更新历史估值。沪深使用东财 datacenter 的 PE-TTM、PB-MRQ、PS-TTM 和总市值，约 8 年。港美股共用百度股市通近三年的 PE-TTM、PB 和总市值，`ps` 留空。部分 ETF 无估值。总市值按标的原币种存储，成交量在沪深以手、港美股以股计。

- 日线可读取当日及更早的收盘估值。分钟线只能读到前一交易日或更早的估值。缺少数据时返回 `NaN`，亏损股 PE 可以为负。
- 单标的策略用无参属性 `ctx.pe`、`ctx.pb`、`ctx.ps`、`ctx.mktcap`。组合策略传入代码，如 `ctx.pb(code)`。三个市场使用同一套策略 API。
- `indicator` 显示本地最新的日频估值及对应日期。

下列示例将技术面信号与基本面过滤结合使用。

```bash
# 单标的:金叉且 PB 低于阈值才买
stockrs backtest strategies/value_sma.rhai --stock 600519 --param pb_max=3,5,8 --optimize sharpe
# 港股同样可用(同一套 ctx.pe/ctx.pb)
stockrs backtest strategies/value_sma.rhai --stock hk00700 --param pb_max=3,5
# 组合:在低 PB 股票池里按动量轮动
stockrs backtest strategies/value_momentum.rhai --universe --currency CNY --param top_n=2,3 --param pb_max=3,5
```

## 基准对比

`--benchmark` 叠加同期指数买入持有对比，输出基准收益、超额收益、Beta、年化 Alpha。
支持别名 `hs300`(沪深300) `zz500`(中证500) `sh`(上证) `sz`(深证) `cyb`(创业板) `kc50`(科创50)：

```bash
stockrs backtest strategies/sma_cross.rhai --stock 600519 --benchmark hs300
```

港股支持 `hsi`（恒生指数）。美股支持 `sp500`（标普 500）、`nasdaq`（纳斯达克综合）、`ndx`（纳斯达克 100）、`dji`（道琼斯工业）。`quote` 和 `indicator` 接受相同别名。持仓分析默认对比对应市场指数，回测使用 `--benchmark` 指定。

基准按市场、指数及周期独立缓存，与同码股票隔离。缺少覆盖回测区间的数据时告警并跳过对比。

## 参数扫描

策略用 `ctx.param(name, default)` 读取可注入参数（`default` 用整数则返回整数、
用小数则返回小数）。`--param key=v1,v2,...` 做网格（可多次指定，笛卡尔积，上限 200）：

```bash
stockrs backtest strategies/sma_cross_param.rhai --stock 600519 \
  --param fast=5,10 --param slow=20,30,60 --optimize sharpe
```

按 `--optimize`（`return` 默认 / `annual` / `sharpe` / `drawdown`）排序，输出各组合的
收益/年化/回撤/夏普/胜率表，`★` 标注最优行。组合回测同样支持扫描。

## 港股支持

港股代码用 `hk` 前缀、`.HK` 后缀,或直接写 5 位以内数字(A股/基金都是 6 位,无歧义):

```bash
stockrs data add hk00700          # 或 00700 / 700,自动补零到 5 位
stockrs quote 00700               # 腾讯控股港币行情(含 PE/PB)
stockrs indicator 00700           # 港股技术指标
stockrs backtest strategies/sma_cross.rhai --stock 00700 --start 2020-01-01
```

- **行情**优先腾讯，备选东财、雪球和新浪。日线与分钟线的选择见下表。
- **每手股数**在 `data add` 时从东财 F10 查询并保存。查询失败时保留原值，首次添加无可用数据时暂按 100 股并提示。可用 `data info 00700` 检查。
- **港股回测费用**按买卖双向印花税 0.1% 加交易费、证监会征费、财汇局征费和结算费估算，默认券商佣金为零。撮合时按每只证券的交易单位取整，并校验取整后的费用是否超出现金。
- **基本面**使用百度股市通提供的近三年日频 PE、PB 和总市值，`ctx.ps` 留空。

## 回测规则

- 初始资金默认 10 万，可用 `--capital` 覆盖
- 沪深沿用原模拟参数，买卖佣金万三，卖出另计千一印花税。港股沿用上文费用模型。
- 美股按整股撮合，默认券商佣金为零。卖出固定按金额的 20.60 / 1,000,000 加每股 0.000195 美元估算，按股部分每笔上限 9.79 美元。参数参考 [SEC 2026 年 4 月费率](https://www.sec.gov/rules-regulations/fee-rate-advisories/2026-2)和 [FINRA TAF 费率表](https://www.finra.org/sites/default/files/2024-11/sr-finra-2024-019.pdf#page=196)。全区间使用同一组假设，未逐年还原历史费率、交易所费用和券商账单舍入。
- 资金不足时按该标的的交易单位下调可买股数。
- **信号在当根 bar 收盘计算，下一根 bar 开盘成交**（日线即次日开盘，分钟线即下一分钟段开盘），避免未来函数

## 数据来源

行情与 K 线分开路由，从左到右尝试。行情按市场和代码匹配，仅补查缺失项。运行 `data info` 可检查本地数据范围和最近写入来源。

| 市场 | 批量行情 | 日 K | 分钟 K | 日频估值 |
| --- | --- | --- | --- | --- |
| 沪深 | 东财 → 腾讯 → 雪球 → 新浪 | 东财 → 腾讯 → 雪球 → 新浪 | 东财 → 雪球 → 新浪 | 东财 datacenter |
| 港股 | 腾讯 → 东财 → 雪球 → 新浪 | 东财 → 腾讯 → 雪球 → Yahoo | 东财 → 雪球 → Yahoo | 百度股市通 |
| 美股 | 腾讯 → 东财 → 雪球 → 新浪 | Yahoo → 腾讯 | Yahoo | 百度股市通 |

- 腾讯美股历史接口需要交易所后缀，程序从行情响应读取，例如 `AAPL.OQ`、`BRK.B.N`、`SPY.AM`。美股单次最多请求 1,000 根，沪深和港股请求 640 根。
- Yahoo Finance Chart 补足美股长历史和分钟线。超时、连接错误或服务器故障时尝试同一数据源的备用入口。接口可用性和返回历史长度由上游决定。港美股的 Yahoo 60 分线由 30 分线合成，保留美股提前收市的尾段，港股午休后重新分组。
- 沪深的新浪日线备用数据未前复权。雪球行情可匿名使用，K 线需要已有的登录凭据。

`quote` 可用 `--source` 强制单一源（不故障切换，失败直接报错），便于排查某源是否可用：

```bash
stockrs quote 600519 --source xueqiu     # eastmoney / tencent / xueqiu / sina
```

**雪球的三个坑**（逆向所得，注释在 `src/data/xueqiu.rs`）：

- **不声明 gzip 会拿到 200 + 空 body**（不是报错码）。项目 reqwest 未开 gzip feature，故手工 `Accept-Encoding: gzip` + flate2 解压
- **UA 不能是 `curl/*`**（直接 403 IP Blacklisted），项目自带 UA 可用
- **K线需要登录 cookie**：匿名调用返回 `error_code 400016`。把浏览器 cookie 里 `xq_a_token` 的值设入环境变量 `XUEQIU_TOKEN` 即可；未设置时该源在日K链上快速失败并切下一个源，行情不受影响

```bash
export XUEQIU_TOKEN='浏览器 cookie 里 xq_a_token 的值'
```

行情缺少 PE/PB 时会回退本地最近日频估值并标 `*`，缺失字段显示 `--`。不同源的估值口径可能不同，新浪美股类别股的 PE 不采用。

### 扩展市场

`src/data/market.rs` 定义市场、币种、代码规范、默认每手股数和交易时长。`src/data/source.rs` 维护行情和 K 线的路由，数据源适配器各自处理供应商代码与字段。`src/data/history.rs` 决定增量区间和复权重取，`src/engine/rules.rs` 选择费用模型。所有市场共用 SQLite、指标和策略执行流程。

**礼貌爬取（避免把接口打挂）：**

- **批量优先**：`quote` 多只、`portfolio list` 刷新用批量接口（新浪 `list=`、腾讯 `q=`、东财 `ulist.np`、雪球 `quotec` 逗号分隔），N 个请求压成 1 个，是最有效的一招
- **有界并发**：`data update` 多只时并发上限 4（`tokio::Semaphore`），只并行网络 IO，SQLite 写入仍串行
- **抖动 + 退避重试**：每请求前加 0~400ms 抖动打散齐射；增量请求失败时退避后再试，合计最多 3 次
- **增量更新**按本地最新日期计算范围。仅支持滚动窗口的接口在本地裁剪，复权变化时重新拉取美股日线

接口均无官方文档，字段由响应结构逆向得到（新浪/腾讯为 GBK 编码，价格缩放、字段顺序等关键点已在代码注释）。新增数据源只需实现 `data::source::{QuoteSource, KlineSource}` trait 并加入切换链。仅供研究学习，风险自负。

联网烟雾测试（默认忽略，不进 CI）：

```bash
cargo test -- --ignored
```

## 开发

```bash
cargo build      # 构建
cargo test       # 离线单元测试及 Linux 下的独立数据库 CLI 测试
```

## License

MIT © wnzzer
