//! 百度股市通日频估值。港股、美股共用字段，市值分别以亿港元、亿美元计。
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;

use super::source::http_client;
use super::{Fundamental, Market};

const URL: &str = "https://finance.baidu.com/opendata";
const PE: &str = "市盈率(TTM)";
const PB: &str = "市净率";
const MV: &str = "总市值";

pub async fn fetch_valuation(
    code: &str,
    market: Market,
    since: Option<&str>,
) -> Result<Vec<Fundamental>> {
    let client = http_client()?;
    let mut map = BTreeMap::new();
    let mut errors = Vec::new();
    for metric in [PE, PB, MV] {
        let rows = match fetch_metric(&client, code, market, metric).await {
            Ok(rows) => rows,
            Err(e) => {
                errors.push(format!("{metric} {e}"));
                continue;
            }
        };
        for (date, v) in rows {
            if since.is_some_and(|start| date.as_str() < start) {
                continue;
            }
            let f = map.entry(date.clone()).or_insert_with(|| Fundamental {
                code: code.to_string(),
                date,
                pe_ttm: None,
                pb_mrq: None,
                // 百度的“市现率”使用现金流，不能填入市销率。
                ps_ttm: None,
                total_mv: None,
            });
            match metric {
                PE => f.pe_ttm = Some(v),
                PB => f.pb_mrq = Some(v),
                MV => f.total_mv = Some(v * 1e8),
                _ => unreachable!(),
            }
        }
    }
    ensure!(errors.len() < 3, "百度估值不可用，{}", errors.join("，"));
    Ok(map.into_values().collect())
}

async fn fetch_metric(
    client: &reqwest::Client,
    code: &str,
    market: Market,
    metric: &str,
) -> Result<Vec<(String, f64)>> {
    let tag = market.as_str().to_ascii_lowercase();
    let json: Value = client
        .get(URL)
        .query(&[
            ("openapi", "1"),
            ("dspName", "iphone"),
            ("tn", "tangram"),
            ("client", "app"),
            ("query", metric),
            ("tag", metric),
            ("code", code),
            ("word", ""),
            ("resource_id", "51171"),
            ("market", &tag),
            ("chart_select", "近三年"),
            ("skip_industry", "1"),
            ("finClientType", "pc"),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("解析百度估值响应失败")?;
    parse_metric(&json, code, market, metric)
}

fn parse_metric(
    json: &Value,
    code: &str,
    market: Market,
    metric: &str,
) -> Result<Vec<(String, f64)>> {
    let Some(result) = json.pointer("/Result/0/DisplayData/resultData/tplData/result") else {
        return Ok(Vec::new());
    };
    // ETF 等可能只有 tags，没有图表。
    let Some(chart) = result.pointer("/chartInfo/0") else {
        return Ok(Vec::new());
    };
    ensure!(
        result["code"] == code && chart["header"][0] == metric,
        "百度返回的标的或指标不符"
    );
    if metric == MV {
        let unit = if market == Market::US {
            "亿美元"
        } else {
            "亿港元"
        };
        ensure!(chart["unit"] == unit, "市值单位与 {unit} 不符");
    }
    Ok(chart["body"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let date = row[0].as_str()?.get(..10)?;
            let value = row[1].as_str()?.parse::<f64>().ok()?;
            value.is_finite().then(|| (date.to_string(), value))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_checks_currency_identity_and_missing_values() {
        let chart = serde_json::json!({"header":[MV], "unit":"亿美元", "body":[
            ["2026-12-23","-"],["2026-12-24","50233.39"], ["2026-12-25","NaN"]
        ]});
        let result = serde_json::json!({"code":"AAPL","chartInfo":[chart]});
        let j = serde_json::json!({"Result":[{"DisplayData":{"resultData":{"tplData":{"result":result}}}}]});
        assert_eq!(
            parse_metric(&j, "AAPL", Market::US, MV).unwrap(),
            [("2026-12-24".to_string(), 50233.39)]
        );
        assert!(parse_metric(&j, "AAPL", Market::HK, MV).is_err());
        assert!(parse_metric(&j, "MSFT", Market::US, MV).is_err());
        assert!(parse_metric(&j, "AAPL", Market::US, PB).is_err());
        assert!(parse_metric(&Value::Null, "SPY", Market::US, PE)
            .unwrap()
            .is_empty());
    }
}
