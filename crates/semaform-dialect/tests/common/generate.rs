//! Expressions made at random, the same for the same seed.

use super::cases::Setting;

/// SplitMix64, which is enough to choose something.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut it = self.0;
        it = (it ^ (it >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        it = (it ^ (it >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        it ^ (it >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(limit).expect("a limit")).expect("an index")
    }

    pub fn of<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

/// In these, `N` is a number, `K` a small whole literal, `T` a text, `D` a date or timestamp,
/// `C` a condition, `U` a unit of time, and `A` anything.
const NUMBERS: &[&str] = &[
    "(N + N)",
    "(N - N)",
    "(N * N)",
    "(N / N)",
    "(N % N)",
    "N + N * N - N",
    "N / N / N",
    "N / K",
    "N * K / 100",
    "-(N)",
    "+(N)",
    "ABS(N)",
    "SIGN(N)",
    "ROUND(N, K)",
    "ROUND(N / N, K)",
    "ROUND(N, -K)",
    "TRUNC(N, K)",
    "TRUNC(N / N, K)",
    "FLOOR(N)",
    "CEIL(N / N)",
    "MOD(N, K)",
    "POWER(N, K)",
    "SQRT(N)",
    "LN(N)",
    "LOG(K, N)",
    "LOG10(N)",
    "EXP(N)",
    "SIN(N)",
    "ATAN2(N, N)",
    "GREATEST(N, N)",
    "LEAST(N, N, K)",
    "COALESCE(N, N, 0)",
    "NULLIF(N, K)",
    "NVL2(N, N, K)",
    "IFF(C, N, N)",
    "ZEROIFNULL(N)",
    "NULLIFZERO(N)",
    "CASE WHEN C THEN N ELSE N END",
    "CASE N WHEN N THEN N END",
    "CAST(N AS DECIMAL(18, 4))",
    "CAST(N AS DECIMAL(38, K))",
    "CAST(N AS INTEGER)",
    "CAST(N AS DOUBLE)",
    "TRY_CAST(N AS DECIMAL(12, 2))",
    "LENGTH(T)",
    "POSITION(T IN T)",
    "DATEDIFF(U, D, D)",
    "EXTRACT(YEAR FROM D)",
    "EXTRACT(DAYOFWEEK FROM D)",
    "HOUR(D)",
    "QUARTER(D)",
    "REGEXP_COUNT(T, T)",
];
const TEXTS: &[&str] = &[
    "T || T",
    "CONCAT(T, N)",
    "CONCAT(T, D)",
    "UPPER(T)",
    "TRIM(T)",
    "LEFT(T, K)",
    "SUBSTRING(T, 1, K)",
    "REPLACE(T, 'a', T)",
    "SPLIT_PART(T, ',', 2)",
    "COALESCE(T, T)",
    "CAST(N AS VARCHAR)",
    "CASE WHEN C THEN T END",
    "REGEXP_REPLACE(T, T, T)",
];
const DATES: &[&str] = &[
    "DATE_TRUNC('month', D)",
    "DATE_TRUNC('week', D)",
    "DATEADD(U, K, D)",
    "DATEADD(U, N, D)",
    "CAST(D AS DATE)",
    "CAST(D AS TIMESTAMP)",
    "GREATEST(D, D)",
    "COALESCE(D, D)",
    "CASE WHEN C THEN D ELSE D END",
];
const CONDITIONS: &[&str] = &[
    "N = N",
    "N < K",
    "N <> N",
    "N IS DISTINCT FROM N",
    "N BETWEEN K AND N",
    "N IN (N, K, K)",
    "T = T",
    "T LIKE T",
    "T NOT ILIKE 'a%'",
    "CONTAINS(T, 'a')",
    "D >= D",
    "D < '2024-01-15'",
    "A IS NULL",
    "A IS NOT NULL",
    "(C AND C)",
    "(C OR C)",
    "NOT (C)",
];
const AGGREGATES: &[&str] = &[
    "SUM(N)",
    "SUM(N) FILTER (WHERE C)",
    "SUM(DISTINCT N)",
    "AVG(N)",
    "AVG(N) FILTER (WHERE C)",
    "COUNT(*)",
    "COUNT(A)",
    "COUNT(DISTINCT A)",
    "COUNT(*) FILTER (WHERE C)",
    "MIN(N)",
    "MAX(N)",
    "MEDIAN(N)",
    "MEDIAN(N) FILTER (WHERE C)",
    "STDDEV(N)",
    "STDDEV_POP(N)",
    "VAR_SAMP(N)",
    "PERCENTILE_DISC(0.9) WITHIN GROUP (ORDER BY N)",
    "PERCENTILE_CONT(0.5) WITHIN GROUP (ORDER BY N)",
    "APPROX_COUNT_DISTINCT(A)",
    "APPROX_PERCENTILE(N, 0.5)",
];
/// What is hard on its own.
const HARD: &[&str] = &[
    "raw + raw",
    "raw || raw",
    "raw = raw OR raw = 1",
    "synced > synced",
    "0.00000000000000000000000000000000000001",
    "0.0000000000000000000000000000000000001",
    "123456789012345678901234567890.12345678",
    "99999999999999999999999999999999999999",
    "123456789012345678901234567890123456789",
    "12e36 * 1e-36",
    "1e-37 / 3",
    "CAST('2024-1-5' AS DATE)",
    "DATE '2024-02-30'",
    "NULL + NULL",
    "GREATEST(NULL, 1)",
    "CURRENT_DATE",
];

struct Maker {
    random: Random,
    /// What is before a column: nothing, or its dataset.
    prefix: &'static str,
    is_in_aggregate: bool,
}

impl Maker {
    fn column(&mut self, names: &[&str]) -> String {
        let name = self.random.of(names);
        format!("{}{name}", self.prefix)
    }

    fn fill(&mut self, template: &str, depth: usize) -> String {
        let mut made = String::new();
        let letters: Vec<_> = template.chars().collect();
        for (index, letter) in letters.iter().enumerate() {
            let is_word = |at: Option<usize>| {
                let at = at.and_then(|it| letters.get(it));
                at.is_some_and(|it| it.is_alphanumeric() || *it == '_')
            };
            let is_single = !is_word(index.checked_sub(1)) && !is_word(index.checked_add(1));
            match letter {
                'N' | 'T' | 'D' | 'C' | 'A' if is_single => {
                    made.push_str(&self.part(*letter, depth));
                }
                'K' if is_single => made.push_str(&self.random.below(13).to_string()),
                'U' if is_single => {
                    let units = ["day", "week", "month", "quarter", "year", "hour", "second"];
                    made.push_str(self.random.of(&units));
                }
                _ => made.push(*letter),
            }
        }
        made
    }

    fn part(&mut self, kind: char, depth: usize) -> String {
        if !self.prefix.is_empty() && !self.is_in_aggregate && kind == 'N' {
            return self.of_rows(depth);
        }
        let is_leaf = depth == 0 || self.random.below(3) == 0;
        let templates = match kind {
            'N' if is_leaf => return self.number(),
            'T' if is_leaf => {
                return match self.random.below(4) {
                    0 => self
                        .random
                        .of(&["'a'", "''", "'it''s \\'", "'5'"])
                        .to_owned(),
                    _ => self.column(&["status", "note"]),
                };
            }
            'D' if is_leaf => {
                return match self.random.below(4) {
                    0 => "DATE '2024-01-15'".to_owned(),
                    1 => "TIMESTAMP '2024-01-15 10:30:00'".to_owned(),
                    _ => self.column(&["ordered", "shipped"]),
                };
            }
            'C' if is_leaf => return self.column(&["flag"]),
            'A' => {
                let kind = ['N', 'T', 'D', 'C'][self.random.below(4)];
                return self.part(kind, depth);
            }
            'N' => NUMBERS,
            'T' => TEXTS,
            'D' => DATES,
            _ => CONDITIONS,
        };
        let template = self.random.of(templates);
        self.fill(template, depth.saturating_sub(1))
    }

    fn number(&mut self) -> String {
        match self.random.below(12) {
            0 => "0".to_owned(),
            1 => self
                .random
                .of(&["2.5", "0.01", "1e3", "100", "7"])
                .to_owned(),
            2 => "NULL".to_owned(),
            _ => {
                let names = [
                    "id",
                    "quantity",
                    "amount",
                    "amount",
                    "price",
                    "price",
                    "rate",
                    "total",
                    "score",
                    "\"we\"\"ird\"",
                    "\"order\"",
                ];
                self.column(&names)
            }
        }
    }

    /// A number made of aggregates.
    fn of_rows(&mut self, depth: usize) -> String {
        if depth > 0 && self.random.below(3) == 0 {
            let template = self.random.of(&NUMBERS[..24]);
            return self.fill(template, depth.saturating_sub(1));
        }
        if self.random.below(8) == 0 {
            return self.random.of(&["AGG(orders.revenue)", "3"]).to_owned();
        }
        let template = self.random.of(AGGREGATES);
        self.is_in_aggregate = true;
        let made = self.fill(template, depth.saturating_sub(1));
        self.is_in_aggregate = false;
        made
    }

    fn special(&mut self) -> String {
        let number = self.number();
        match self.random.below(7) {
            // More refusals than are listed.
            0 => vec!["ABS(raw) IS NULL"; 21 + self.random.below(5)].join(" AND "),
            1 => {
                let length = 2 + self.random.below(29);
                let mut made = number;
                for _ in 0..length {
                    let op = self.random.of(&[" + ", " - ", " * ", " / "]);
                    made = format!("{made}{op}{}", self.number());
                }
                made
            }
            2 => {
                let depth = 1 + self.random.below(100);
                format!("{}{number}{}", "-(".repeat(depth), ")".repeat(depth))
            }
            // Doubles with each level, up to over the limit.
            3 => {
                let depth = 1 + self.random.below(30);
                let open = "GREATEST(1, SIGN(".repeat(depth);
                format!("{open}{number}{}", "))".repeat(depth))
            }
            4 => {
                let depth = 1 + self.random.below(20);
                let open = "DATE_TRUNC('week', ".repeat(depth);
                format!("{open}ordered{}", ")".repeat(depth))
            }
            _ => self.random.of(HARD).to_owned(),
        }
    }
}

/// The most candidates in a row that the checker may refuse.
const MAX_REFUSED: usize = 1_000;

/// Gives a kind, an expression that the checker accepts, and the shop with it, as often as
/// asked for.
pub fn each(seed: u64, count: usize, mut give: impl FnMut(&'static str, &str, Setting)) {
    let mut maker = Maker {
        random: Random(seed),
        prefix: "",
        is_in_aggregate: false,
    };
    let mut made = 0;
    let mut patience = Patience::new(MAX_REFUSED);
    while made < count {
        let chosen = maker.random.below(20);
        let (kind, expression) = if chosen == 0 {
            maker.prefix = "";
            ("field", maker.special())
        } else if chosen < 12 {
            maker.prefix = "";
            let of = ['N', 'N', 'N', 'T', 'D', 'C'][maker.random.below(6)];
            ("field", maker.part(of, 3))
        } else {
            maker.prefix = "orders.";
            ("model_metric", maker.of_rows(3))
        };
        match Setting::new(kind, &expression) {
            Ok(setting) => {
                give(kind, &expression, setting);
                made += 1;
                patience.accepted();
            }
            Err(error) => assert!(
                patience.refused(),
                "with the seed {seed}, nothing is accepted: {expression}
{error}"
            ),
        }
    }
}

/// How many more candidates can be refused in a row.
pub struct Patience {
    most: usize,
    left: usize,
}

impl Patience {
    pub fn new(most: usize) -> Self {
        Self { most, left: most }
    }

    pub fn accepted(&mut self) {
        self.left = self.most;
    }

    /// False if that was one too many.
    pub fn refused(&mut self) -> bool {
        self.left = self.left.saturating_sub(1);
        self.left > 0
    }
}
