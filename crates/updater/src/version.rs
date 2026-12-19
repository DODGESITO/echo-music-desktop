//! Release numbers like "2.0.0", "2.0.0-beta.2" or "v1.3.6".

use std::cmp::Ordering;

fn split(v: &str) -> (Vec<u64>, Option<&str>) {
    let v = v.trim();
    let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
    let v = v.split('+').next().unwrap_or(v);
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    let numbers = core
        .split('.')
        .map(|p| {
            p.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .unwrap_or(0)
        })
        .collect();
    (numbers, pre)
}

pub fn is_prerelease(v: &str) -> bool {
    split(v).1.is_some()
}

/// Numeric parts first ("1.10.0" > "1.9.2"); with the same numbers a release is above its
/// betas ("2.0.0" > "2.0.0-beta.3"), and betas compare by their numbers ("beta.10" > "beta.9").
pub fn compare(a: &str, b: &str) -> Ordering {
    let (na, pa) = split(a);
    let (nb, pb) = split(b);
    for i in 0..na.len().max(nb.len()) {
        let (x, y) = (na.get(i).unwrap_or(&0), nb.get(i).unwrap_or(&0));
        if x != y {
            return x.cmp(y);
        }
    }
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => {
            let (mut ia, mut ib) = (pa.split('.'), pb.split('.'));
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(x), Some(y)) => {
                        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            _ => x.cmp(y),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                }
            }
        }
    }
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    current != "dev" && compare(remote, current) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_releases_and_betas() {
        assert!(is_newer("1.10.0", "1.9.2"));
        assert!(is_newer("v2.0.0", "1.3.6"));
        assert!(is_newer("2.0.0", "2.0.0-beta.3"));
        assert!(is_newer("2.0.0-beta.10", "2.0.0-beta.9"));
        assert!(is_newer("2.0.0-beta.1", "2.0.0-alpha.1"));
        assert!(!is_newer("2.0.0-beta.1", "2.0.0"));
        assert!(!is_newer("1.3.6", "1.3.6"));
        assert!(!is_newer("1.3", "1.3.0"));
        assert!(!is_newer("9.0.0", "dev"));
        assert!(is_prerelease("2.0.0-beta.1") && !is_prerelease("2.0.0"));
    }
}
