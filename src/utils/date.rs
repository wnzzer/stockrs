//! 极简日期工具,只依赖 std,替代 chrono(省去 chrono + iana-time-zone + num-traits)。
//! 日期使用交易所本地时间。

use crate::data::Currency;

use std::time::{SystemTime, UNIX_EPOCH};

/// 以标的市场所在地为准，和运行 CLI 的机器时区无关。
pub fn today(currency: Currency) -> String {
    let (y, m, d) = civil_from_days(local_day(now_ms() / 1000, currency));
    format!("{:04}-{:02}-{:02}", y, m, d)
}

/// 从 date("YYYY-MM-DD")到今天的自然日天数;date 非法时返回 None。
pub fn days_since(date: &str, currency: Currency) -> Option<i64> {
    Some(local_day(now_ms() / 1000, currency) - parse_ymd(date)?)
}

/// 现在距 epoch 的毫秒数。
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// "YYYY-MM-DD" → 该日北京时间 00:00 距 epoch 的毫秒数;date 非法时返回 None。
pub fn to_epoch_ms(date: &str) -> Option<i64> {
    // 北京时间 00:00 比 UTC 同日 00:00 早 8 小时。
    parse_ymd(date).map(|d| (d * 86_400 - 8 * 3_600) * 1_000)
}

/// epoch 毫秒 → 北京时间 "YYYY-MM-DD";with_time 为真时附 " HH:MM"(分钟线用)。
pub fn from_epoch_ms(ms: i64, with_time: bool) -> String {
    format_epoch(ms.div_euclid(1000), 8 * 3600, with_time)
}

/// 行情接口给出每个交易日各自的 UTC 偏移量（美股跨夏令时时不能用当前偏移）。
pub fn format_epoch(seconds: i64, offset: i64, with_time: bool) -> String {
    let secs = seconds + offset;
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    if with_time {
        let rem = secs.rem_euclid(86_400);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            y,
            m,
            d,
            rem / 3_600,
            (rem % 3_600) / 60
        )
    } else {
        format!("{:04}-{:02}-{:02}", y, m, d)
    }
}

/// 当前行情的时间戳转换为市场当地时间。无效、缺失的时间戳不显示。
pub fn quote_timestamp(seconds: i64, currency: Currency) -> Option<String> {
    (1_167_609_600..4_102_444_800)
        .contains(&seconds)
        .then(|| format_epoch(seconds, utc_offset(seconds, currency), true))
}

/// 校验并统一行情源的本地日期和时分，秒数略去。
pub fn quote_time(day: &str, time: &str) -> Option<String> {
    let day = day.replace('/', "-");
    let time = time.get(..5)?;
    if day.len() != 10
        || !day.is_ascii()
        || !time.is_ascii()
        || &day[4..5] != "-"
        || &day[7..8] != "-"
        || &time[2..3] != ":"
    {
        return None;
    }
    let d = parse_ymd(&day)?;
    let hour = time[..2].parse::<u32>().ok()?;
    let minute = time[3..].parse::<u32>().ok()?;
    if hour >= 24 || minute >= 60 || format_epoch(d * 86400, 0, false) != day {
        return None;
    }
    Some(format!("{day} {hour:02}:{minute:02}"))
}

fn local_day(seconds: i64, currency: Currency) -> i64 {
    (seconds + utc_offset(seconds, currency)).div_euclid(86_400)
}

/// 纽约自 2007 年起在三月第二个周日 07:00 UTC 进入夏令时，
/// 十一月第一个周日 06:00 UTC 退出。历史分钟线使用供应商给出的逐日时区。
fn utc_offset(seconds: i64, currency: Currency) -> i64 {
    let hours = match currency {
        Currency::Cny | Currency::Hkd => 8,
        Currency::Usd => {
            let (year, _, _) = civil_from_days(seconds.div_euclid(86_400));
            let first_sunday = |month| {
                let day = days_from_civil(year, month, 1);
                day + (3 - day).rem_euclid(7) // epoch 是周四
            };
            let start = (first_sunday(3) + 7) * 86_400 + 7 * 3600;
            let end = first_sunday(11) * 86_400 + 6 * 3600;
            if (start..end).contains(&seconds) {
                -4
            } else {
                -5
            }
        }
    };
    hours * 3600
}

/// "YYYYMMDD" → "YYYY-MM-DD"，0 表示不限日期。
pub fn dash_date(s: &str) -> String {
    if s.len() != 8 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return String::new();
    }
    format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..])
}

/// 解析 "YYYY-MM-DD" 为距 1970-01-01 的天数。
pub fn parse_ymd(s: &str) -> Option<i64> {
    let mut it = s.splitn(3, '-');
    let y: i64 = it.next()?.trim().parse().ok()?;
    let m: i64 = it.next()?.trim().parse().ok()?;
    let d: i64 = it.next()?.trim().parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// 公历日期 → 距 1970-01-01 的天数(Howard Hinnant 算法,public domain)。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400; // [0, 399]
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146097 + doe - 719468
}

/// 距 1970-01-01 的天数 → 公历日期。
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_known_dates() {
        // 1970-01-01 是第 0 天
        assert_eq!(parse_ymd("1970-01-01"), Some(0));
        // 2000-01-01 距 epoch 10957 天
        assert_eq!(parse_ymd("2000-01-01"), Some(10957));
        // 往返一致
        for &(y, m, d) in &[(2024, 2, 29), (1999, 12, 31), (2025, 7, 14)] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }

    #[test]
    fn days_between_dates() {
        let a = parse_ymd("2024-01-01").unwrap();
        let b = parse_ymd("2024-12-31").unwrap();
        assert_eq!(b - a, 365); // 2024 是闰年
    }

    #[test]
    fn epoch_ms_roundtrip_beijing() {
        // 北京时间 2024-01-02 00:00 = UTC 2024-01-01 16:00
        let ms = to_epoch_ms("2024-01-02").unwrap();
        assert_eq!(
            ms,
            (parse_ymd("2024-01-02").unwrap() * 86_400 - 8 * 3_600) * 1_000
        );
        assert_eq!(from_epoch_ms(ms, false), "2024-01-02");
        assert_eq!(from_epoch_ms(ms, true), "2024-01-02 00:00");
        // 盘中时刻:北京 2024-01-02 14:30
        let intraday = ms + (14 * 3_600 + 30 * 60) * 1_000;
        assert_eq!(from_epoch_ms(intraday, true), "2024-01-02 14:30");
        assert_eq!(from_epoch_ms(intraday, false), "2024-01-02");
    }

    #[test]
    fn market_calendar_differs_across_midnight_and_dst() {
        for (date, is_summer) in [
            ("2026-03-08", false),
            ("2026-03-09", true),
            ("2026-11-01", true),
            ("2026-11-02", false),
        ] {
            let day = parse_ymd(date).unwrap();
            let t = day * 86_400 + 4 * 3600 + 30 * 60;
            assert_eq!(
                local_day(t, Currency::Usd),
                if is_summer { day } else { day - 1 }
            );
            assert_eq!(local_day(t, Currency::Hkd), day);
            assert_eq!(local_day(t + 13 * 3600, Currency::Cny), day + 1);
            assert_eq!(local_day(t + 13 * 3600, Currency::Usd), day);
        }
    }

    #[test]
    fn quote_dates_do_not_use_the_computer_timezone() {
        let t = parse_ymd("2026-12-24").unwrap() * 86400 + 18 * 3600;
        assert_eq!(
            quote_timestamp(t, Currency::Usd).as_deref(),
            Some("2026-12-24 13:00")
        );
        assert_eq!(
            quote_timestamp(t, Currency::Hkd).as_deref(),
            Some("2026-12-25 02:00")
        );
        assert_eq!(quote_timestamp(0, Currency::Usd), None);
        assert_eq!(
            quote_time("2026/12/24", "13:00:01").as_deref(),
            Some("2026-12-24 13:00")
        );
        assert_eq!(quote_time("2026/02/29", "13:00:01"), None);
        assert_eq!(quote_time("2026/12/24", "24:00:00"), None);
    }

    #[test]
    fn bad_input_is_none() {
        assert!(parse_ymd("2024-13-01").is_none());
        assert!(parse_ymd("not-a-date").is_none());
        assert!(parse_ymd("2024-01").is_none());
    }
}
