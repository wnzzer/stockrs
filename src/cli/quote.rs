use anyhow::{anyhow, Result};
use comfy_table::Table;

use crate::data::{benchmark, resolve_input, source, Store};

pub async fn run(codes: Vec<String>, force_source: Option<&str>) -> Result<()> {
    if codes.is_empty() {
        return Err(anyhow!("请提供至少一个股票代码"));
    }
    let mut reqs = Vec::with_capacity(codes.len());
    for input in &codes {
        let (code, market) =
            resolve_input(input).ok_or_else(|| anyhow!("无法识别的代码 {}", input))?;
        reqs.push((code, market));
    }

    let (quotes, failed) = match force_source {
        Some(name) => source::fetch_quotes_from(name, &reqs).await?,
        None => source::fetch_quotes(&reqs).await?,
    };

    // 行情源未给出 PE/PB 时回退本地基本面表(东财 datacenter / 百度,
    // 与行情主机独立,行情主机挂了它常仍可用)。best-effort:开库失败就跳过兜底。
    let store = Store::open_default().ok();

    let mut table = Table::new();
    table.set_header(vec![
        "代码",
        "名称",
        "市场",
        "币种",
        "现价",
        "涨跌",
        "涨跌幅",
        "今开",
        "最高",
        "最低",
        "昨收",
        "PE",
        "PB",
        "来源",
        "市场当地时间",
    ]);
    let fv = |o: Option<f64>, mark: &str| match o {
        Some(x) => format!("{:.2}{}", x, mark),
        None => "--".to_string(),
    };
    let mut used_local = false;
    let mut has_us = false;
    for (q, src) in quotes {
        has_us |= q.market == crate::data::Market::US;
        let (mut pe, mut pb) = (q.pe, q.pb);
        let (mut pe_mark, mut pb_mark) = ("", "");
        let is_index = benchmark::is_index(&q.code, q.market);
        let name = if !q.name.is_empty() {
            q.name
        } else if is_index {
            benchmark::resolve(&q.code)
                .map(|(_, name, _)| name.to_string())
                .unwrap_or_default()
        } else {
            store
                .as_ref()
                .and_then(|db| db.get_stock(&q.code).ok().flatten())
                .map(|s| s.name)
                .unwrap_or_default()
        };
        if !is_index && (pe.is_none() || pb.is_none()) {
            if let Some(f) = store
                .as_ref()
                .and_then(|s| s.latest_fundamental(&q.code).ok().flatten())
            {
                if pe.is_none() && f.pe_ttm.is_some() {
                    pe = f.pe_ttm;
                    pe_mark = "*";
                    used_local = true;
                }
                if pb.is_none() && f.pb_mrq.is_some() {
                    pb = f.pb_mrq;
                    pb_mark = "*";
                    used_local = true;
                }
            }
        }
        table.add_row(vec![
            q.code,
            name,
            q.market.as_str().to_string(),
            q.market.currency().to_string(),
            format!("{:.2}", q.price),
            format!("{:+.2}", q.change),
            format!("{:+.2}%", q.change_pct * 100.0),
            format!("{:.2}", q.open),
            format!("{:.2}", q.high),
            format!("{:.2}", q.low),
            format!("{:.2}", q.prev_close),
            fv(pe, pe_mark),
            fv(pb, pb_mark),
            src.to_string(),
            q.as_of.unwrap_or_else(|| "--".into()),
        ]);
    }
    println!("{table}");
    if has_us {
        println!("美股时间为纽约时间，常规时段报价可能延迟，不含盘前盘后");
    }
    if used_local {
        println!("* PE/PB 来自本地最近一次保存的日频估值，可能滞后");
    }
    if !failed.is_empty() {
        eprintln!("以下代码未查到行情：{}", failed.join(", "));
    }
    Ok(())
}
