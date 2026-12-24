//! Утилиты: время ISO-8601 (UTC), идентификаторы документов, случайные токены.

use std::time::{SystemTime, UNIX_EPOCH};

use rand::Rng;

/// UTC ISO-8601 с миллисекундами, как new Date().toISOString() в прототипе.
pub fn now_iso() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    iso_from_unix(d.as_secs() as i64, d.subsec_millis())
}

pub fn iso_from_unix(secs: i64, millis: u32) -> String {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // гражданская дата из дней от эпохи (алгоритм Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
}

/// Идентификатор документа: префикс + случайная часть + хвост времени (как uid прототипа).
pub fn uid(prefix: &str) -> String {
    let mut rng = rand::thread_rng();
    let part: String = (0..6)
        .map(|_| {
            let n = rng.gen_range(0..36);
            std::char::from_digit(n, 36).unwrap()
        })
        .collect();
    let mut t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let mut digits = Vec::new();
    while t > 0 {
        digits.push(std::char::from_digit((t % 36) as u32, 36).unwrap());
        t /= 36;
    }
    let s: String = digits.into_iter().rev().collect();
    let tail = &s[s.len().saturating_sub(3)..];
    format!("{prefix}_{part}{tail}")
}

pub fn rand_token(bytes: usize) -> String {
    let mut rng = rand::thread_rng();
    (0..bytes).map(|_| format!("{:02x}", rng.gen::<u8>())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_epoch() {
        assert_eq!(iso_from_unix(0, 0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn iso_known_date() {
        // 2026-12-24 00:00:00 UTC = 1798070400
        assert_eq!(iso_from_unix(1798070400, 0), "2026-12-24T00:00:00.000Z");
    }

    #[test]
    fn uid_shape() {
        let id = uid("vm");
        assert!(id.starts_with("vm_"));
        assert!(id.len() >= 10);
    }
}