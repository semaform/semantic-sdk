//! Reads `signatures.tsv`, which was written by hand from the specification.

/// What a function takes and gives, as the file has it.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: &'static str,
    pub parameters: Vec<Parameter>,
    /// What the item in `WITHIN GROUP` needs.
    pub sort_item: Option<Parameter>,
    pub result: &'static str,
    pub null_for_null: bool,
    pub nulls: &'static str,
    pub empty: &'static str,
    pub clauses: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug)]
pub struct Parameter {
    pub need: &'static str,
    pub rule: Option<&'static str>,
    pub is_constant: bool,
    pub is_optional: bool,
    pub is_repeated: bool,
}

impl Parameter {
    fn read(text: &'static str) -> Self {
        let is_repeated = text.ends_with("...");
        let text = text.trim_end_matches("...");
        let is_optional = text.ends_with('?');
        let text = text.trim_end_matches('?');
        let is_constant = text.contains('!');
        let (need, rule) = match text.split_once(['!', ':']) {
            Some((need, rule)) => (need, Some(rule)),
            None => (text, None),
        };
        Self {
            need,
            rule,
            is_constant,
            is_optional,
            is_repeated,
        }
    }
}

impl Row {
    pub fn is_scalar(&self) -> bool {
        self.clauses.is_empty()
    }

    pub fn is_aggregate(&self) -> bool {
        self.empty != "-"
    }

    pub fn takes(&self, clause: &str) -> bool {
        self.clauses.contains(&clause)
    }

    /// How many arguments are needed.
    pub fn least(&self) -> usize {
        let needed = self.parameters.iter();
        needed
            .filter(|it| !it.is_optional && !it.is_repeated)
            .count()
    }

    pub fn repeats(&self) -> bool {
        self.parameters.iter().any(|it| it.is_repeated)
    }

    /// The most arguments that a call without repeated ones has.
    pub fn most(&self) -> usize {
        let listed = self.parameters.iter();
        listed.filter(|it| !it.is_repeated).count()
    }
}

pub fn rows() -> Vec<Row> {
    let lines = include_str!("../signatures.tsv").lines();
    let lines = lines.filter(|line| !line.starts_with('#'));
    lines
        .map(|line| {
            let cells: Vec<&'static str> = line.split('\t').collect();
            let [
                name,
                parameters,
                result,
                null_for_null,
                nulls,
                empty,
                clauses,
                _,
                _,
            ] = cells[..]
            else {
                panic!("{line}");
            };
            let (parameters, sort_item) = match parameters.split_once("; ") {
                Some((parameters, item)) => (parameters, Some(Parameter::read(item))),
                None => (parameters, None),
            };
            let parameters = parameters.split(", ").filter(|it| !it.is_empty());
            Row {
                name,
                parameters: parameters.map(Parameter::read).collect(),
                sort_item,
                result,
                null_for_null: null_for_null == "yes",
                nulls,
                empty,
                clauses: clauses.split(' ').filter(|it| !it.is_empty()).collect(),
            }
        })
        .collect()
}
