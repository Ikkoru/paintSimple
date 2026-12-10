//! A small command-line parser: `--name value`, `--name=value` and flags.

use crate::Res;
use std::str::FromStr;

pub struct Args {
    items: Vec<String>,
    used: Vec<bool>,
}

impl Args {
    pub fn new(items: &[String]) -> Self {
        Self { items: items.to_vec(), used: vec![false; items.len()] }
    }

    /// The value of `--name V` or `--name=V`. The value is taken verbatim
    /// even when it starts with `-` (`--args "--pos 1,2,3,4"`), so read
    /// every valued option before the flags.
    pub fn value(&mut self, name: &str) -> Res<Option<String>> {
        let prefix = format!("{name}=");
        let mut found = None;
        let mut i = 0;
        while i < self.items.len() {
            if self.used[i] {
                i += 1;
                continue;
            }
            let v = if self.items[i] == name {
                let v = self.items.get(i + 1).ok_or_else(|| format!("{name} needs a value"))?.clone();
                self.used[i] = true;
                self.used[i + 1] = true;
                i += 2;
                v
            } else if let Some(v) = self.items[i].strip_prefix(&prefix) {
                let v = v.to_string();
                self.used[i] = true;
                i += 1;
                v
            } else {
                i += 1;
                continue;
            };
            if found.replace(v).is_some() {
                return Err(format!("{name} given twice"));
            }
        }
        Ok(found)
    }

    pub fn num<T: FromStr>(&mut self, name: &str, default: T) -> Res<T> {
        match self.value(name)? {
            Some(s) => parse_num(name, &s),
            None => Ok(default),
        }
    }

    pub fn flag(&mut self, name: &str) -> bool {
        let mut hit = false;
        for (item, used) in self.items.iter().zip(self.used.iter_mut()) {
            if !*used && item == name {
                *used = true;
                hit = true;
            }
        }
        hit
    }

    /// Fails on anything no option consumed.
    pub fn finish(self) -> Res<()> {
        let left: Vec<&str> =
            self.items.iter().zip(&self.used).filter(|(_, u)| !**u).map(|(s, _)| s.as_str()).collect();
        if left.is_empty() { Ok(()) } else { Err(format!("unexpected argument(s): {}", left.join(" "))) }
    }
}

pub fn parse_num<T: FromStr>(name: &str, s: &str) -> Res<T> {
    s.trim().parse().map_err(|_| format!("{name}: cannot read '{s}' as a number"))
}

/// `n` comma-separated integers, such as `X,Y` or `X,Y,W,H`.
pub fn parse_ints(name: &str, s: &str, n: usize) -> Res<Vec<i32>> {
    let v: Vec<i32> = s.split(',').map(|p| parse_num(name, p)).collect::<Res<_>>()?;
    if v.len() == n { Ok(v) } else { Err(format!("{name}: expected {n} comma-separated integers, got '{s}'")) }
}

pub fn parse_pair(name: &str, s: &str) -> Res<(i32, i32)> {
    let v = parse_ints(name, s, 2)?;
    Ok((v[0], v[1]))
}

/// `RRGGBB` (an optional leading `#` is accepted) as 0xRRGGBB.
pub fn parse_rgb(name: &str, s: &str) -> Res<u32> {
    let t = s.trim().trim_start_matches('#');
    if t.len() != 6 {
        return Err(format!("{name}: expected RRGGBB, got '{s}'"));
    }
    u32::from_str_radix(t, 16).map_err(|_| format!("{name}: expected RRGGBB, got '{s}'"))
}
