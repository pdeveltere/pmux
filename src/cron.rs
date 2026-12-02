//! Cron schedules ("0 8 * * 1-5", "@daily"), matched in local time.
//!
//! Five fields: minute, hour, day of month, month, day of week (0 or 7 = Sunday). Each is `*`,
//! a number or name (`jan`, `mon`), a range `a-b`, a step `*/n` or `a-b/n`, or a list of those.
//! As in cron, when both day fields are restricted a day matching either runs.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cron {
    min: u64,
    hour: u64,
    dom: u64,
    month: u64,
    dow: u64,
    /// Day of month / day of week restricted (not `*`).
    dom_set: bool,
    dow_set: bool,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl Cron {
    pub fn parse(s: &str) -> Result<Cron, String> {
        let s = s.trim();
        let s = match s {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            _ => s,
        };
        let f: Vec<&str> = s.split_whitespace().collect();
        let [mi, h, dom, mo, dow] = f[..] else {
            return Err(format!("'{s}': want 5 fields (minute hour day month weekday)"));
        };
        let mut dw = field(dow, 0, 7, &DAYS, 0)?;
        if dw & (1 << 7) != 0 {
            dw = (dw | 1) & !(1 << 7);
        }
        Ok(Cron {
            min: field(mi, 0, 59, &[], 0)?,
            hour: field(h, 0, 23, &[], 0)?,
            dom: field(dom, 1, 31, &[], 0)?,
            month: field(mo, 1, 12, &MONTHS, 1)?,
            dow: dw,
            dom_set: dom != "*",
            dow_set: dow != "*",
        })
    }

    /// Does the day `tm` falls on run?
    fn day_ok(&self, tm: &libc::tm) -> bool {
        if self.month & (1 << (tm.tm_mon + 1)) == 0 {
            return false;
        }
        let dom = self.dom & (1 << tm.tm_mday) != 0;
        let dow = self.dow & (1 << tm.tm_wday) != 0;
        match (self.dom_set, self.dow_set) {
            (true, true) => dom || dow,
            (true, false) => dom,
            (false, true) => dow,
            (false, false) => true,
        }
    }

    /// The first run strictly after unix time `t` (seconds), within four years.
    pub fn next_after(&self, t: i64) -> Option<i64> {
        let mut tm = local(t - t.rem_euclid(60) + 60);
        for _ in 0..366 * 4 {
            if self.day_ok(&tm) {
                for h in tm.tm_hour..24 {
                    if self.hour & (1 << h) == 0 {
                        continue;
                    }
                    let from = if h == tm.tm_hour { tm.tm_min } else { 0 };
                    let Some(m) = (from..60).find(|m| self.min & (1 << m) != 0) else { continue };
                    let at = make(&libc::tm { tm_hour: h, tm_min: m, tm_sec: 0, tm_isdst: -1, ..tm });
                    // A time skipped by a DST change doesn't exist that day.
                    let got = local(at);
                    if at > t && got.tm_hour == h && got.tm_min == m {
                        return Some(at);
                    }
                }
            }
            tm = local(make(&libc::tm {
                tm_mday: tm.tm_mday + 1,
                tm_hour: 0,
                tm_min: 0,
                tm_sec: 0,
                tm_isdst: -1,
                ..tm
            }));
        }
        None
    }
}

/// One field as a bitmask of allowed values; `names[i]` stands for `i + base`.
fn field(s: &str, lo: u32, hi: u32, names: &[&str], base: u32) -> Result<u64, String> {
    let num = |p: &str| -> Result<u32, String> {
        let l = p.to_ascii_lowercase();
        if let Some(i) = names.iter().position(|n| *n == l) {
            return Ok(i as u32 + base);
        }
        let n: u32 = p.parse().map_err(|_| format!("'{p}' isn't a number"))?;
        if n < lo || n > hi {
            return Err(format!("{n} is outside {lo}-{hi}"));
        }
        Ok(n)
    };
    let mut bits = 0u64;
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => (r, st.parse::<u32>().ok().filter(|n| *n > 0).ok_or(format!("bad step in '{part}'"))?),
            None => (part, 1),
        };
        let (a, b) = match range {
            "*" => (lo, hi),
            r => match r.split_once('-') {
                Some((a, b)) => (num(a)?, num(b)?),
                // "5/15" means from 5 to the end, like cron.
                None if step > 1 => (num(r)?, hi),
                None => (num(r)?, num(r)?),
            },
        };
        if a > b {
            return Err(format!("'{range}' runs backwards"));
        }
        for v in (a..=b).step_by(step as usize) {
            bits |= 1 << v;
        }
    }
    Ok(bits)
}

/// Unix time `t` in the local time zone.
pub fn local(t: i64) -> libc::tm {
    // SAFETY: localtime_r only writes the tm it's given.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(t as libc::time_t), &raw mut tm);
        tm
    }
}

/// Local time `tm` (fields may overflow, e.g. day 32) as unix time.
fn make(tm: &libc::tm) -> i64 {
    let mut tm = *tm;
    // SAFETY: mktime only normalizes the tm it's given.
    unsafe { libc::mktime(&raw mut tm) as i64 }
}

/// Seconds since the epoch, now.
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// When `at` is, said briefly from `now`: "14:30" today, "tomorrow 08:00" or "yesterday 08:00",
/// "Mon 08:00" within a week,
/// else "12 Mar 08:00".
pub fn when(at: i64, now: i64) -> String {
    let (a, n) = (local(at), local(now));
    let hm = format!("{:02}:{:02}", a.tm_hour, a.tm_min);
    let days = day_number(&a) - day_number(&n);
    match days {
        0 => hm,
        1 => format!("tomorrow {hm}"),
        -1 => format!("yesterday {hm}"),
        -6..=-2 | 2..=6 => format!("{} {hm}", cap(DAYS[a.tm_wday as usize])),
        _ => format!("{} {} {hm}", a.tm_mday, cap(MONTHS[a.tm_mon as usize])),
    }
}

/// Days since the epoch of a local date (for counting days between two).
fn day_number(tm: &libc::tm) -> i64 {
    let (y, m, d) = (i64::from(tm.tm_year) + 1900, i64::from(tm.tm_mon) + 1, i64::from(tm.tm_mday));
    let (y, m) = if m <= 2 { (y - 1, m + 12) } else { (y, m) };
    365 * y + y / 4 - y / 100 + y / 400 + (153 * (m - 3) + 2) / 5 + d
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: i32, d: i32, h: i32, mi: i32) -> i64 {
        // SAFETY: zeroed tm is valid input.
        let tm = libc::tm {
            tm_year: y - 1900,
            tm_mon: mo - 1,
            tm_mday: d,
            tm_hour: h,
            tm_min: mi,
            tm_isdst: -1,
            ..unsafe { std::mem::zeroed() }
        };
        make(&tm)
    }

    #[test]
    fn parses() {
        assert!(Cron::parse("0 8 * * 1-5").is_ok());
        assert!(Cron::parse("*/15 9-17 * * mon-fri").is_ok());
        assert!(Cron::parse("@daily").is_ok());
        assert!(Cron::parse("0 8 * *").is_err());
        assert!(Cron::parse("60 * * * *").is_err());
        assert!(Cron::parse("0 8 * * 5-1").is_err());
        assert_eq!(Cron::parse("0 0 * * 7").unwrap(), Cron::parse("0 0 * * 0").unwrap());
    }

    #[test]
    fn next_runs() {
        // 2026-12-01 is a Tuesday.
        let c = Cron::parse("0 8 * * 1-5").unwrap();
        assert_eq!(c.next_after(at(2026, 12, 1, 7, 59)), Some(at(2026, 12, 1, 8, 0)));
        assert_eq!(c.next_after(at(2026, 12, 1, 8, 0)), Some(at(2026, 12, 2, 8, 0)));
        // Friday after 8 → Monday.
        assert_eq!(c.next_after(at(2026, 12, 4, 9, 0)), Some(at(2026, 12, 7, 8, 0)));
        let q = Cron::parse("*/15 * * * *").unwrap();
        assert_eq!(q.next_after(at(2026, 12, 1, 10, 7)), Some(at(2026, 12, 1, 10, 15)));
        assert_eq!(q.next_after(at(2026, 12, 1, 23, 50)), Some(at(2026, 12, 2, 0, 0)));
        // Month end and either-day rule.
        let m = Cron::parse("30 6 1 * *").unwrap();
        assert_eq!(m.next_after(at(2026, 12, 15, 0, 0)), Some(at(2027, 1, 1, 6, 30)));
        let e = Cron::parse("0 0 13 * fri").unwrap();
        assert_eq!(e.next_after(at(2026, 12, 1, 0, 0)), Some(at(2026, 12, 4, 0, 0)));
        assert_eq!(Cron::parse("0 0 30 2 *").unwrap().next_after(at(2026, 1, 1, 0, 0)), None);
    }

    #[test]
    fn when_reads() {
        let n = at(2026, 12, 1, 10, 0);
        assert_eq!(when(at(2026, 12, 1, 14, 30), n), "14:30");
        assert_eq!(when(at(2026, 12, 2, 8, 0), n), "tomorrow 08:00");
        assert_eq!(when(at(2026, 12, 4, 8, 0), n), "Fri 08:00");
        assert_eq!(when(at(2027, 1, 1, 6, 30), n), "1 Jan 06:30");
        assert_eq!(when(at(2026, 11, 30, 8, 0), n), "yesterday 08:00");
        assert_eq!(when(at(2026, 11, 27, 8, 0), n), "Fri 08:00");
    }
}
