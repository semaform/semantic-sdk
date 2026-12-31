//! Reads just the SQL for Databricks that the crate writes.

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    /// In backticks.
    Name(String),
    /// A word that is not in backticks, in upper case.
    Word(String),
    Text(String),
    Number(String),
    Mark(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Decimal(u32, u32),
    Int,
    Double,
    Text,
    Boolean,
    Date,
    Timestamp,
}

#[derive(Clone, Debug)]
pub enum Sql {
    Null,
    Name(String),
    Text(String),
    Number(String),
    Boolean(bool),
    /// `DATE'…'` and `TIMESTAMP_NTZ'…'`
    Typed(To, String),
    Minus(Box<Sql>),
    Not(Box<Sql>),
    /// Arithmetic, `||`, a comparison, `AND` and `OR`.
    Pair(&'static str, Box<Sql>, Box<Sql>),
    IsNull(Box<Sql>),
    IsDistinct(Box<Sql>, Box<Sql>),
    Between(Box<Sql>, Box<Sql>, Box<Sql>),
    In(Box<Sql>, Vec<Sql>),
    Like {
        text: Box<Sql>,
        pattern: Box<Sql>,
        ignores_case: bool,
    },
    Case {
        operand: Option<Box<Sql>>,
        branches: Vec<(Sql, Sql)>,
        otherwise: Option<Box<Sql>>,
    },
    Cast {
        value: Box<Sql>,
        to: To,
        is_try: bool,
    },
    Extract(String, Box<Sql>),
    /// `DATEADD(unit, count, moment)`
    Add(String, Box<Sql>, Box<Sql>),
    Trim {
        side: String,
        set: Box<Sql>,
        text: Box<Sql>,
    },
    Call {
        name: String,
        is_distinct: bool,
        has_star: bool,
        arguments: Vec<Sql>,
        /// The key of `WITHIN GROUP`, and whether it is descending.
        order: Option<(Box<Sql>, bool)>,
    },
}

type Read<T = Sql> = Result<T, String>;

const MARKS: [&str; 17] = [
    "<=", ">=", "<>", "||", "<", ">", "=", "+", "-", "*", "/", "%", "(", ")", ",", ".", "[",
];

fn tokens(sql: &str) -> Read<Vec<Token>> {
    let mut found: Vec<Token> = Vec::new();
    let mut rest = sql;
    while let Some(first) = rest.chars().next() {
        if first == ' ' {
            rest = &rest[1..];
        } else if first == '`' {
            let mut name = String::new();
            rest = &rest[1..];
            loop {
                let (part, after) = rest.split_once('`').ok_or("a name without an end")?;
                name.push_str(part);
                rest = after;
                match rest.strip_prefix('`') {
                    Some(after) => rest = after,
                    None => break,
                }
                name.push('`');
            }
            found.push(Token::Name(name));
        } else if first == '\'' {
            let (text, after) = text(&rest[1..])?;
            if matches!(found.last(), Some(Token::Text(_))) {
                return Err("texts next to each other".into());
            }
            found.push(Token::Text(text));
            rest = after;
        } else if first.is_ascii_digit() {
            let is_part = |it: char| !(it.is_ascii_digit() || it == '.');
            let (number, after) = rest.split_at(rest.find(is_part).unwrap_or(rest.len()));
            found.push(Token::Number(number.into()));
            rest = after;
        } else if first.is_ascii_alphabetic() {
            let is_part = |it: char| !(it.is_ascii_alphanumeric() || it == '_');
            let (word, after) = rest.split_at(rest.find(is_part).unwrap_or(rest.len()));
            found.push(Token::Word(word.to_ascii_uppercase()));
            rest = after;
        } else {
            let mark = MARKS.iter().find(|it| rest.starts_with(**it));
            let mark = mark.ok_or_else(|| format!("the character {first:?}"))?;
            found.push(Token::Mark(mark));
            rest = &rest[mark.len()..];
        }
    }
    Ok(found)
}

/// The value of a text, and what is after it.
fn text(sql: &str) -> Read<(String, &str)> {
    let mut value = String::new();
    let mut chars = sql.char_indices();
    while let Some((place, it)) = chars.next() {
        if it == '\'' {
            return Ok((value, &sql[place + 1..]));
        }
        if it != '\\' {
            value.push(it);
            continue;
        }
        let (_, escaped) = chars.next().ok_or("a text without an end")?;
        match escaped {
            'n' => value.push('\n'),
            'r' => value.push('\r'),
            't' => value.push('\t'),
            'b' => value.push('\u{8}'),
            'Z' => value.push('\u{1a}'),
            '%' | '_' => {
                value.push('\\');
                value.push(escaped);
            }
            'u' | 'U' | '0'..='9' => return Err("a code point".into()),
            _ => value.push(escaped),
        }
    }
    Err("a text without an end".into())
}

struct Reader {
    tokens: Vec<Token>,
    place: usize,
}

pub fn parse(sql: &str) -> Read {
    let tokens = tokens(sql)?;
    let mut reader = Reader { tokens, place: 0 };
    let found = reader.or()?;
    match reader.tokens.get(reader.place) {
        None => Ok(found),
        Some(it) => Err(format!("{it:?} after the end")),
    }
}

fn boxed(it: Sql) -> Box<Sql> {
    Box::new(it)
}

impl Reader {
    fn mark(&mut self, mark: &str) -> bool {
        let is_next = matches!(self.tokens.get(self.place), Some(Token::Mark(it)) if *it == mark);
        self.place += usize::from(is_next);
        is_next
    }

    fn word(&mut self, word: &str) -> bool {
        let is_next = matches!(self.tokens.get(self.place), Some(Token::Word(it)) if it == word);
        self.place += usize::from(is_next);
        is_next
    }

    fn needs(&mut self, what: &str) -> Read<()> {
        if self.mark(what) || self.word(what) {
            return Ok(());
        }
        Err(format!(
            "{:?} in place of {what}",
            self.tokens.get(self.place)
        ))
    }

    fn next(&mut self) -> Read<Token> {
        let token = self.tokens.get(self.place).cloned();
        self.place += 1;
        token.ok_or_else(|| "the end".into())
    }

    fn or(&mut self) -> Read {
        let mut left = self.and()?;
        while self.word("OR") {
            left = Sql::Pair("OR", boxed(left), boxed(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Read {
        let mut left = self.not()?;
        while self.word("AND") {
            left = Sql::Pair("AND", boxed(left), boxed(self.not()?));
        }
        Ok(left)
    }

    fn not(&mut self) -> Read {
        if self.word("NOT") {
            return Ok(Sql::Not(boxed(self.not()?)));
        }
        self.predicate()
    }

    /// At most one of these: how several of them bind is not relied on.
    fn predicate(&mut self) -> Read {
        let left = self.sum()?;
        for mark in ["<=", ">=", "<>", "<", ">", "="] {
            if self.mark(mark) {
                let right = self.sum()?;
                let mark = MARKS.iter().find(|it| **it == mark).expect("a mark");
                return Ok(Sql::Pair(mark, boxed(left), boxed(right)));
            }
        }
        if self.word("IS") {
            let is_not = self.word("NOT");
            let found = if self.word("DISTINCT") {
                self.needs("FROM")?;
                Sql::IsDistinct(boxed(left), boxed(self.sum()?))
            } else {
                self.needs("NULL")?;
                Sql::IsNull(boxed(left))
            };
            return Ok(negated(found, is_not));
        }
        let is_not = self.word("NOT");
        let found = if self.word("BETWEEN") {
            let low = self.sum()?;
            self.needs("AND")?;
            Sql::Between(boxed(left), boxed(low), boxed(self.sum()?))
        } else if self.word("IN") {
            self.needs("(")?;
            Sql::In(boxed(left), self.list()?)
        } else if self.word("LIKE") {
            Sql::Like {
                text: boxed(left),
                pattern: boxed(self.sum()?),
                ignores_case: false,
            }
        } else if self.word("ILIKE") {
            Sql::Like {
                text: boxed(left),
                pattern: boxed(self.sum()?),
                ignores_case: true,
            }
        } else if is_not {
            return Err("NOT before nothing".into());
        } else {
            return Ok(left);
        };
        Ok(negated(found, is_not))
    }

    fn sum(&mut self) -> Read {
        let mut left = self.product()?;
        while let Some(mark) = ["+", "-", "||"].into_iter().find(|it| self.mark(it)) {
            left = Sql::Pair(mark, boxed(left), boxed(self.product()?));
        }
        Ok(left)
    }

    fn product(&mut self) -> Read {
        let mut left = self.sign()?;
        while let Some(mark) = ["*", "/", "%"].into_iter().find(|it| self.mark(it)) {
            left = Sql::Pair(mark, boxed(left), boxed(self.sign()?));
        }
        Ok(left)
    }

    fn sign(&mut self) -> Read {
        if self.mark("-") {
            return Ok(Sql::Minus(boxed(self.sign()?)));
        }
        if self.mark("+") {
            return self.sign();
        }
        self.primary()
    }

    /// Up to the closing parenthesis.
    fn list(&mut self) -> Read<Vec<Sql>> {
        let mut found = Vec::new();
        if self.mark(")") {
            return Ok(found);
        }
        loop {
            found.push(self.or()?);
            if !self.mark(",") {
                self.needs(")")?;
                return Ok(found);
            }
        }
    }

    fn primary(&mut self) -> Read {
        let word = match self.next()? {
            Token::Name(it) => return Ok(Sql::Name(it)),
            Token::Text(it) => return Ok(Sql::Text(it)),
            Token::Number(it) => return Ok(Sql::Number(it)),
            Token::Mark("(") => {
                let found = self.or()?;
                self.needs(")")?;
                return Ok(found);
            }
            Token::Mark(it) => return Err(format!("the mark {it}")),
            Token::Word(it) => it,
        };
        match word.as_str() {
            "NULL" => return Ok(Sql::Null),
            "TRUE" => return Ok(Sql::Boolean(true)),
            "FALSE" => return Ok(Sql::Boolean(false)),
            "CASE" => return self.case(),
            "DATE" | "TIMESTAMP_NTZ" => {
                let to = if word == "DATE" {
                    To::Date
                } else {
                    To::Timestamp
                };
                return match self.next()? {
                    Token::Text(it) => Ok(Sql::Typed(to, it)),
                    it => Err(format!("{it:?} after {word}")),
                };
            }
            _ => {}
        }
        self.needs("(")?;
        match word.as_str() {
            "CAST" | "TRY_CAST" => {
                let value = boxed(self.or()?);
                self.needs("AS")?;
                let to = self.to()?;
                self.needs(")")?;
                let is_try = word == "TRY_CAST";
                Ok(Sql::Cast { value, to, is_try })
            }
            "EXTRACT" => {
                let Token::Word(field) = self.next()? else {
                    return Err("no field".into());
                };
                self.needs("FROM")?;
                let from = self.or()?;
                self.needs(")")?;
                Ok(Sql::Extract(field, boxed(from)))
            }
            "DATEADD" => {
                let Token::Word(unit) = self.next()? else {
                    return Err("no unit".into());
                };
                self.needs(",")?;
                let count = boxed(self.or()?);
                self.needs(",")?;
                let moment = boxed(self.or()?);
                self.needs(")")?;
                Ok(Sql::Add(unit, count, moment))
            }
            "TRIM" => {
                let sides = ["BOTH", "LEADING", "TRAILING"];
                let side = sides.into_iter().find(|it| self.word(it));
                let side = side.ok_or("TRIM without a side")?.into();
                let set = boxed(self.or()?);
                self.needs("FROM")?;
                let text = boxed(self.or()?);
                self.needs(")")?;
                Ok(Sql::Trim { side, set, text })
            }
            _ => self.call(word),
        }
    }

    fn call(&mut self, name: String) -> Read {
        let has_star = self.mark("*");
        let is_distinct = self.word("DISTINCT");
        let arguments = self.list()?;
        let mut order = None;
        if self.word("WITHIN") {
            for it in ["GROUP", "(", "ORDER", "BY"] {
                self.needs(it)?;
            }
            let key = boxed(self.or()?);
            order = Some((key, self.word("DESC")));
            self.needs(")")?;
        }
        Ok(Sql::Call {
            name,
            is_distinct,
            has_star,
            arguments,
            order,
        })
    }

    fn case(&mut self) -> Read {
        let mut operand = None;
        if !self.word("WHEN") {
            operand = Some(boxed(self.or()?));
            self.needs("WHEN")?;
        }
        let mut branches = Vec::new();
        loop {
            let condition = self.or()?;
            self.needs("THEN")?;
            branches.push((condition, self.or()?));
            if !self.word("WHEN") {
                break;
            }
        }
        let mut otherwise = None;
        if self.word("ELSE") {
            otherwise = Some(boxed(self.or()?));
        }
        self.needs("END")?;
        Ok(Sql::Case {
            operand,
            branches,
            otherwise,
        })
    }

    fn to(&mut self) -> Read<To> {
        let Token::Word(word) = self.next()? else {
            return Err("no type".into());
        };
        Ok(match word.as_str() {
            "INT" => To::Int,
            "DOUBLE" => To::Double,
            "STRING" => To::Text,
            "BOOLEAN" => To::Boolean,
            "DATE" => To::Date,
            "TIMESTAMP_NTZ" => To::Timestamp,
            "DECIMAL" => {
                self.needs("(")?;
                let precision = self.digits()?;
                self.needs(",")?;
                let scale = self.digits()?;
                self.needs(")")?;
                if !(1..=38).contains(&precision) || scale > precision {
                    return Err(format!("DECIMAL({precision}, {scale})"));
                }
                To::Decimal(precision, scale)
            }
            _ => return Err(format!("the type {word}")),
        })
    }

    fn digits(&mut self) -> Read<u32> {
        match self.next()? {
            Token::Number(it) => it.parse().map_err(|_| it),
            it => Err(format!("{it:?} in place of digits")),
        }
    }
}

fn negated(it: Sql, is_not: bool) -> Sql {
    if is_not { Sql::Not(boxed(it)) } else { it }
}
