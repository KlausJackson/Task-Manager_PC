//! Small formulas such as `0.5 + 0.1 * sin(p * tau + t)`, read once and then worked out many
//! times per picture. A theme file describes everything that moves with them.

use std::collections::HashMap;

/// Names every formula knows, in the order of `Scope::own`.
pub(crate) const OWN: [&str; 6] = ["t", "p", "i", "n", "w", "h"];
pub(crate) const P: usize = 1;
pub(crate) const I: usize = 2;
pub(crate) const N: usize = 3;

/// What the names in a formula stand for right now.
#[derive(Default)]
pub(crate) struct Scope {
    /// `t` seconds, `p` place along the shape from 0 to 1, `i` of `n`, and the size `w` x `h`.
    pub own: [f32; OWN.len()],
    /// Values from the app, in the order of `Names::signals`.
    pub signals: Vec<f32>,
    pub bands: Vec<f32>,
}

/// Collected while reading a theme.
#[derive(Default)]
pub(crate) struct Names {
    pub signals: Vec<String>,
    /// Shortcuts from the theme's `let`.
    pub lets: HashMap<String, String>,
    /// Parts read so far. Shortcuts made of shortcuts can grow without end.
    pub parts: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op { Add, Sub, Mul, Div, Rem, Pow, Lt, Gt, Le, Ge, Eq, Ne, And, Or }

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Func {
    Sin, Cos, Abs, Floor, Ceil, Round, Fract, Sqrt, Exp, Sign, Min, Max, Clamp, Mix, Step, Smooth,
    Rand, Noise, Band, RimX, RimY, OutX, OutY,
}

/// Name, meaning, fewest and most values it takes.
const FUNCS: &[(&str, Func, usize, usize)] = &[
    ("sin", Func::Sin, 1, 1), ("cos", Func::Cos, 1, 1), ("abs", Func::Abs, 1, 1),
    ("floor", Func::Floor, 1, 1), ("ceil", Func::Ceil, 1, 1), ("round", Func::Round, 1, 1),
    ("fract", Func::Fract, 1, 1), ("sqrt", Func::Sqrt, 1, 1), ("exp", Func::Exp, 1, 1),
    ("sign", Func::Sign, 1, 1), ("min", Func::Min, 2, 2), ("max", Func::Max, 2, 2),
    ("clamp", Func::Clamp, 3, 3), ("mix", Func::Mix, 3, 3), ("step", Func::Step, 2, 2),
    ("smooth", Func::Smooth, 3, 3), ("rand", Func::Rand, 1, 3), ("noise", Func::Noise, 1, 2),
    ("band", Func::Band, 1, 1), ("rimx", Func::RimX, 1, 1), ("rimy", Func::RimY, 1, 1),
    ("outx", Func::OutX, 1, 1), ("outy", Func::OutY, 1, 1),
];

#[derive(Clone, Debug)]
pub(crate) enum Formula {
    Num(f32),
    Own(usize),
    Signal(usize),
    Bin(Op, Box<[Formula; 2]>),
    If(Box<[Formula; 3]>),
    Call(Func, Vec<Formula>),
}
impl Formula {
    pub fn read(text: &str, names: &mut Names) -> Result<Self, String> {
        Self::nested(text, names, 0)
    }

    fn nested(text: &str, names: &mut Names, depth: usize) -> Result<Self, String> {
        // Also stops shortcuts that use each other in a circle, and endless brackets.
        if depth > 24 {
            return Err("goes around in circles or is nested too deeply".into());
        }
        if text.len() > 2000 {
            return Err("is too long".into());
        }
        let mut r = Reader { rest: text.trim_start(), names, depth };
        let f = r.choice()?;
        match r.rest.chars().next() {
            None => Ok(f),
            Some(c) => Err(format!("has an unexpected “{c}”")),
        }
    }

    pub fn at(&self, s: &Scope) -> f32 {
        let v = self.raw(s);
        if v.is_finite() { v } else { 0.0 }
    }

    fn raw(&self, s: &Scope) -> f32 {
        match self {
            Self::Num(v) => *v,
            Self::Own(i) => s.own[*i],
            Self::Signal(i) => s.signals.get(*i).copied().unwrap_or(0.0),
            Self::If(c) => if c[0].raw(s) != 0.0 { c[1].raw(s) } else { c[2].raw(s) },
            Self::Bin(op, c) => {
                let (a, b) = (c[0].raw(s), c[1].raw(s));
                let truth = |v: bool| v as u8 as f32;
                match op {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div => if b == 0.0 { 0.0 } else { a / b },
                    Op::Rem => if b == 0.0 { 0.0 } else { a.rem_euclid(b) },
                    Op::Pow => a.powf(b),
                    Op::Lt => truth(a < b),
                    Op::Gt => truth(a > b),
                    Op::Le => truth(a <= b),
                    Op::Ge => truth(a >= b),
                    Op::Eq => truth(a == b),
                    Op::Ne => truth(a != b),
                    Op::And => truth(a != 0.0 && b != 0.0),
                    Op::Or => truth(a != 0.0 || b != 0.0),
                }
            }
            Self::Call(f, args) => {
                let v = |i: usize| args.get(i).map_or(0.0, |a| a.raw(s));
                match f {
                    Func::Sin => v(0).sin(),
                    Func::Cos => v(0).cos(),
                    Func::Abs => v(0).abs(),
                    Func::Floor => v(0).floor(),
                    Func::Ceil => v(0).ceil(),
                    Func::Round => v(0).round(),
                    Func::Fract => v(0) - v(0).floor(),
                    Func::Sqrt => v(0).max(0.0).sqrt(),
                    Func::Exp => v(0).exp(),
                    Func::Sign => if v(0) == 0.0 { 0.0 } else { v(0).signum() },
                    Func::Min => v(0).min(v(1)),
                    Func::Max => v(0).max(v(1)),
                    Func::Clamp => v(0).min(v(2)).max(v(1)),
                    Func::Mix => { let k = v(2); v(0) * (1.0 - k) + v(1) * k }
                    Func::Step => truth_step(v(0), v(1)),
                    Func::Smooth => {
                        let (a, b) = (v(0), v(1));
                        let k = if a == b { truth_step(a, v(2)) } else { ((v(2) - a) / (b - a)).clamp(0.0, 1.0) };
                        k * k * (3.0 - 2.0 * k)
                    }
                    Func::Rand => rand(v(0), v(1), v(2)),
                    Func::Noise => noise(v(0), v(1)),
                    Func::Band => band(&s.bands, v(0)),
                    Func::RimX => rim(v(0), s).0,
                    Func::RimY => rim(v(0), s).1,
                    Func::OutX => rim(v(0), s).2,
                    Func::OutY => rim(v(0), s).3,
                }
            }
        }
    }
}

fn truth_step(edge: f32, v: f32) -> f32 {
    if v < edge { 0.0 } else { 1.0 }
}

/// Always the same number from 0 to 1 for the same values.
fn rand(a: f32, b: f32, c: f32) -> f32 {
    let mut h = 0x9e37_79b9u32;
    for v in [a, b, c] {
        // Adding zero turns -0 into 0.
        h = (h ^ (v + 0.0).to_bits()).wrapping_mul(0x85eb_ca6b);
        h ^= h >> 13;
        h = h.wrapping_mul(0xc2b2_ae35);
        h ^= h >> 16;
    }
    (h >> 8) as f32 / (1 << 24) as f32
}

/// Changes smoothly from -1 to 1.
fn noise(x: f32, y: f32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let ease = |k: f32| k * k * (3.0 - 2.0 * k);
    let (kx, ky) = (ease(x - x0), ease(y - y0));
    let row = |y: f32| rand(x0, y, 7.0) * (1.0 - kx) + rand(x0 + 1.0, y, 7.0) * kx;
    (row(y0) * (1.0 - ky) + row(y0 + 1.0) * ky) * 2.0 - 1.0
}

fn band(bands: &[f32], p: f32) -> f32 {
    let Some(last) = bands.len().checked_sub(1) else { return 0.0 };
    let at = p.clamp(0.0, 1.0) * last as f32;
    let i = at as usize;
    let k = at - i as f32;
    // Rounded, so that waves made of this have no corners.
    let k = k * k * (3.0 - 2.0 * k);
    bands[i] * (1.0 - k) + bands[(i + 1).min(last)] * k
}

/// A point on the outline, clockwise from the top left, and the way out from there. The way out
/// has the same length on every side: 1 is as long as the shorter side.
fn rim(p: f32, s: &Scope) -> (f32, f32, f32, f32) {
    let (w, h) = (s.own[4].max(1.0), s.own[5].max(1.0));
    let (ox, oy) = (w.min(h) / w, w.min(h) / h);
    let d = (p - p.floor()) * 2.0 * (w + h);
    if d < w {
        (d / w, 0.0, 0.0, -oy)
    } else if d < w + h {
        (1.0, (d - w) / h, ox, 0.0)
    } else if d < 2.0 * w + h {
        (1.0 - (d - w - h) / w, 1.0, 0.0, oy)
    } else {
        (0.0, 1.0 - (d - 2.0 * w - h) / h, -ox, 0.0)
    }
}

struct Reader<'a, 'n> {
    rest: &'a str,
    names: &'n mut Names,
    depth: usize,
}

impl Reader<'_, '_> {
    fn eat(&mut self, sign: &str) -> bool {
        let Some(rest) = self.rest.strip_prefix(sign) else { return false };
        self.rest = rest.trim_start();
        true
    }

    fn need(&mut self, sign: &str) -> Result<(), String> {
        if self.eat(sign) { Ok(()) } else { Err(format!("is missing a “{sign}”")) }
    }

    fn choice(&mut self) -> Result<Formula, String> {
        self.depth += 1;
        if self.depth > 48 {
            return Err("is nested too deeply".into());
        }
        let c = self.binary(0)?;
        let f = if self.eat("?") {
            let yes = self.choice()?;
            self.need(":")?;
            Formula::If(Box::new([c, yes, self.choice()?]))
        } else {
            c
        };
        self.depth -= 1;
        Ok(f)
    }

    fn binary(&mut self, level: usize) -> Result<Formula, String> {
        // Longer signs first, so that `<=` is not read as `<`.
        const LEVELS: &[&[(&str, Op)]] = &[
            &[("||", Op::Or)],
            &[("&&", Op::And)],
            &[("<=", Op::Le), (">=", Op::Ge), ("==", Op::Eq), ("!=", Op::Ne), ("<", Op::Lt), (">", Op::Gt)],
            &[("+", Op::Add), ("-", Op::Sub)],
            &[("*", Op::Mul), ("/", Op::Div), ("%", Op::Rem)],
        ];
        let Some(signs) = LEVELS.get(level) else { return self.minus() };
        let mut left = self.binary(level + 1)?;
        while let Some((_, op)) = signs.iter().find(|(sign, _)| self.eat(sign)) {
            let right = self.binary(level + 1)?;
            left = tidy(Formula::Bin(*op, Box::new([left, right])));
        }
        Ok(left)
    }

    fn minus(&mut self) -> Result<Formula, String> {
        let mut flip = false;
        while self.eat("-") {
            flip = !flip;
        }
        let base = self.atom()?;
        let f = if self.eat("^") {
            self.depth += 1;
            if self.depth > 48 {
                return Err("is nested too deeply".into());
            }
            let power = self.minus()?;
            self.depth -= 1;
            tidy(Formula::Bin(Op::Pow, Box::new([base, power])))
        } else {
            base
        };
        Ok(if flip { tidy(Formula::Bin(Op::Mul, Box::new([Formula::Num(-1.0), f]))) } else { f })
    }

    fn atom(&mut self) -> Result<Formula, String> {
        self.names.parts += 1;
        if self.names.parts > 50_000 {
            return Err("makes the theme too large".into());
        }
        if self.eat("(") {
            let f = self.choice()?;
            self.need(")")?;
            return Ok(f);
        }
        let len = |ok: fn(char) -> bool| self.rest.find(|c| !ok(c)).unwrap_or(self.rest.len());
        let digits = len(|c| c.is_ascii_digit() || c == '.');
        if digits > 0 {
            let (n, rest) = self.rest.split_at(digits);
            self.rest = rest.trim_start();
            return n.parse().map(Formula::Num).map_err(|_| format!("has “{n}”, which is not a number"));
        }
        let letters = len(|c| c.is_ascii_alphanumeric() || c == '_');
        if letters == 0 {
            return Err(match self.rest.chars().next() {
                Some(c) => format!("has an unexpected “{c}”"),
                None => "ends too early".into(),
            });
        }
        let (name, rest) = self.rest.split_at(letters);
        self.rest = rest.trim_start();
        if self.eat("(") {
            let Some(&(_, f, least, most)) = FUNCS.iter().find(|f| f.0 == name) else {
                return Err(format!("uses “{name}()”, which does not exist"));
            };
            let mut args = vec![self.choice()?];
            while self.eat(",") {
                args.push(self.choice()?);
            }
            self.need(")")?;
            if !(least..=most).contains(&args.len()) {
                return Err(format!("gives “{name}()” {} values instead of {least}", args.len()));
            }
            return Ok(Formula::Call(f, args));
        }
        if let Some(i) = OWN.iter().position(|n| *n == name) {
            return Ok(Formula::Own(i));
        }
        match name {
            "pi" => return Ok(Formula::Num(std::f32::consts::PI)),
            "tau" => return Ok(Formula::Num(std::f32::consts::TAU)),
            _ => {}
        }
        if let Some(text) = self.names.lets.get(name).cloned() {
            return Formula::nested(&text, self.names, self.depth + 1).map_err(|e| format!("uses “{name}”, which {e}"));
        }
        let known = self.names.signals.iter().position(|n| n == name);
        Ok(Formula::Signal(known.unwrap_or_else(|| {
            self.names.signals.push(name.into());
            self.names.signals.len() - 1
        })))
    }
}

/// Works out what never changes right away.
fn tidy(f: Formula) -> Formula {
    match &f {
        Formula::Bin(_, c) if matches!(**c, [Formula::Num(_), Formula::Num(_)]) => Formula::Num(f.at(&Scope::default())),
        _ => f,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(text: &str) -> f32 {
        let mut names = Names { lets: [("two".into(), "1 + 1".into())].into(), ..Default::default() };
        let f = Formula::read(text, &mut names).unwrap();
        let signals = names.signals.iter().map(|n| if n == "bass" { 0.5 } else { 0.0 }).collect();
        f.at(&Scope { own: [3.0, 0.25, 1.0, 5.0, 200.0, 100.0], signals, bands: vec![0.0, 1.0] })
    }

    #[test]
    fn calculates() {
        for (text, want) in [
            ("1 + 2 * 3", 7.0), ("(1 + 2) * 3", 9.0), ("-2 ^ 2", -4.0), ("2 ^ -1", 0.5), ("10 - 3 - 2", 5.0),
            ("two * 3", 6.0), ("bass * t", 1.5), ("unknown + 1", 1.0), ("p < 0.5 ? 1 : 2", 1.0),
            ("t >= 3 && i != 2", 1.0), ("clamp(7, 0, 2)", 2.0), ("mix(0, 10, .5)", 5.0), ("band(0.5)", 0.5),
            ("-1 % 3", 2.0), ("1 / 0", 0.0), ("0 ^ -1", 0.0), ("smooth(0, 1, 0.5)", 0.5),
        ] {
            assert!((calc(text) - want).abs() < 1e-5, "{text} gave {}", calc(text));
        }
    }

    #[test]
    fn random_is_repeatable_and_in_range() {
        for i in 0..500 {
            let r = rand(i as f32, 1.5, 0.0);
            assert!((0.0..1.0).contains(&r));
            assert_eq!(r, rand(i as f32, 1.5, 0.0));
            assert!((-1.0..=1.0).contains(&noise(i as f32 * 0.37, 2.2)));
        }
    }

    #[test]
    fn walks_around_the_outline() {
        assert_eq!((calc("rimx(0)"), calc("rimy(0)")), (0.0, 0.0));
        assert!((calc("rimx(1/3)") - 1.0).abs() < 1e-4);
        assert!((calc("rimy(0.75)") - 1.0).abs() < 1e-4);
        assert_eq!(calc("outy(0.1)"), -1.0);
        assert_eq!(calc("outx(0.4)"), 0.5);
    }

    #[test]
    fn refuses_nonsense() {
        let mut names = Names { lets: [("a".into(), "b".into()), ("b".into(), "a".into())].into(), ..Default::default() };
        let deep = "(".repeat(900);
        let powers = "2^".repeat(900);
        for bad in ["", "1 +", "(1", "1 2", "foo(1)", "sin()", "min(1)", "a", "1..2", "$", &deep, &powers] {
            assert!(Formula::read(bad, &mut names).is_err(), "{bad}");
        }
    }
}
