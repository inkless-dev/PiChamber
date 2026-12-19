//! Module docs.
use std::collections::HashMap;
use std::fmt::{self, Display};

/// A point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point<T: Copy + Default = f32> {
    pub x: T,
    y: T,
}

pub enum Shape<'a> {
    Circle { r: f64 },
    Label(&'a str),
    Empty,
}

impl<T: Copy + Default + Display> Display for Point<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

macro_rules! square {
    ($e:expr) => {
        $e * $e
    };
}

pub(crate) async fn run(input: &[u8], map: &mut HashMap<String, Vec<u32>>) -> Result<usize, Box<dyn std::error::Error>> {
    let mut total = 0usize;
    let raw = r#"raw "quoted" string"#;
    let ch = '\n';
    for (i, b) in input.iter().enumerate().filter(|(_, b)| **b != b'\0') {
        total += square!(*b as usize) + i;
        if total > 0xFF_FF { break; }
    }
    /* block /* nested */ comment */
    map.entry(raw.to_owned()).or_default().push(1_000 as u32);
    const LIMIT: f64 = 1.5e-3;
    static NAME: &str = "pc";
    let closure = |x: i32| -> i32 { x.pow(2) };
    match Some(ch) {
        Some('a'..='z') | None => Ok(total),
        Some(c) if c.is_ascii() => Err(format!("bad {c:?}").into()),
        _ => unreachable!(),
    }
}
