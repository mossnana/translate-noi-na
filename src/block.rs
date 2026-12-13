#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Heading(usize),
    Paragraph,
    Item(String),
    Row,
    Code,
    Formula,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
    pub codes: Vec<String>,
    pub phrases: Vec<String>,
}

impl Block {
    pub fn new(kind: Kind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            codes: Vec::new(),
            phrases: Vec::new(),
        }
    }

    pub fn translatable(&self) -> bool {
        !matches!(self.kind, Kind::Code | Kind::Formula)
            && self.text.chars().filter(|c| c.is_alphabetic()).count() > 1
    }
}
