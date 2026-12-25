//! Command-line options and the models Claude may use.

use std::time::Duration;

use crate::budget::DOLLAR;

/// Prices are dollars per million tokens, from docs.grok.com/developers/pricing on 2026-12-25.
pub struct Model {
    pub name: &'static str,
    input: f64,
    output: f64,
}

pub const MODELS: [Model; 4] = [
    Model { name: "grok-4.7", input: 2.0, output: 6.0 },
    Model { name: "grok-4.6", input: 2.0, output: 6.0 },
    Model { name: "grok-4.5", input: 2.0, output: 6.0 },
    Model { name: "grok-4.3", input: 1.25, output: 2.5 },
];

const POST_PRICE: f64 = 0.005;
/// A generous guess at the tokens one search uses.
const EXPECTED_INPUT: f64 = 40_000.0;
pub const MAX_OUTPUT: u32 = 8_000;

impl Model {
    pub fn find(name: &str) -> Option<&'static Self> {
        MODELS.iter().find(|m| m.name == name)
    }

    pub fn price(&self) -> String {
        format!("${:.2} in, ${:.2} out per million tokens, plus $0.005 per post", self.input, self.output)
    }

    /// What to set aside for one search. The real cost replaces it afterwards.
    pub fn reserve(&self, posts: u32) -> u64 {
        let tokens = (EXPECTED_INPUT * self.input + f64::from(MAX_OUTPUT) * self.output) / 1e6;
        ((f64::from(posts) * POST_PRICE + tokens) * DOLLAR as f64) as u64
    }
}

pub struct Options {
    pub preferred: &'static Model,
    pub allowed: Vec<&'static Model>,
    pub daily_limit: u64,
    pub max_posts: u32,
    pub idle_lock: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            preferred: &MODELS[0],
            allowed: MODELS.iter().collect(),
            daily_limit: 2 * DOLLAR,
            max_posts: 50,
            idle_lock: Duration::from_secs(15 * 60),
        }
    }
}

fn model(name: &str) -> Result<&'static Model, String> {
    Model::find(name).ok_or_else(|| {
        format!("unknown model. Known models: {}", MODELS.iter().map(|m| m.name).collect::<Vec<_>>().join(", "))
    })
}

fn number(text: &str, name: &str, low: f64, high: f64) -> Result<f64, String> {
    text.parse()
        .ok()
        .filter(|n| (low..=high).contains(n))
        .ok_or_else(|| format!("{name} must be a number from {low} to {high}"))
}

impl Options {
    /// Errors never repeat an unknown option, in case someone puts a key there.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        for arg in args {
            let (name, value) = arg.split_once('=').ok_or("options look like --name=value")?;
            match name {
                "--preferred" => options.preferred = model(value)?,
                "--allow-models" => {
                    options.allowed = value.split(',').map(|m| model(m.trim())).collect::<Result<_, _>>()?;
                }
                "--daily-limit" => {
                    options.daily_limit = (number(value, name, 0.0, 100.0)? * DOLLAR as f64) as u64;
                }
                "--max-posts" => options.max_posts = number(value, name, 1.0, 250.0)? as u32,
                "--idle-lock" => {
                    options.idle_lock = Duration::from_secs_f64(number(value, name, 1.0, 240.0)? * 60.0);
                }
                _ => return Err("unknown option. Run grok-mcp help to see them".into()),
            }
        }
        if !options.allowed.iter().any(|m| m.name == options.preferred.name) {
            options.allowed.insert(0, options.preferred);
        }
        Ok(options)
    }

    pub fn allowed_names(&self) -> Vec<&'static str> {
        self.allowed.iter().map(|m| m.name).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_every_option() {
        let o = parse(&["--preferred=grok-4.3", "--allow-models=grok-4.7, grok-4.6", "--daily-limit=0.5", "--max-posts=20", "--idle-lock=5"]).unwrap();
        assert_eq!(o.preferred.name, "grok-4.3");
        assert_eq!(o.allowed_names(), ["grok-4.3", "grok-4.7", "grok-4.6"]);
        assert_eq!((o.daily_limit, o.max_posts, o.idle_lock.as_secs()), (DOLLAR / 2, 20, 300));
    }

    #[test]
    fn refuses_bad_values_without_repeating_them() {
        for bad in ["--preferred=grok-4-1", "--daily-limit=NaN", "--daily-limit=-1", "--daily-limit=inf", "--max-posts=0", "--idle-lock=0", "--key=xai-SECRET", "xai-SECRET", "--base-url=http://x"] {
            let error = parse(&[bad]).err().expect(bad);
            assert!(!error.contains("SECRET"));
        }
    }
}
