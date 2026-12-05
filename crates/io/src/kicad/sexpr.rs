// ported from: io/kicad/SexprNode.java

#[derive(Clone, Debug, PartialEq)]
pub enum Sexpr {
    Atom(String),
    List(SexprNode),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SexprNode {
    pub keyword: String,
    pub children: Vec<Sexpr>,
}

impl SexprNode {
    pub fn parse(text: &str) -> Result<SexprNode, String> {
        let mut chars = text.char_indices().peekable();
        let mut stack: Vec<SexprNode> = Vec::new();
        let mut root = None;

        while let Some((_, c)) = chars.next() {
            match c {
                '(' => {
                    let keyword = read_atom(&mut chars)?;
                    stack.push(SexprNode {
                        keyword,
                        children: Vec::new(),
                    });
                }
                ')' => {
                    let node = stack.pop().ok_or("unbalanced ')' in s-expression")?;

                    match stack.last_mut() {
                        Some(parent) => parent.children.push(Sexpr::List(node)),
                        None => {
                            root = Some(node);
                            break;
                        }
                    }
                }
                c if c.is_whitespace() => {}
                _ => {
                    let atom = read_atom_from(c, &mut chars)?;
                    let parent = stack.last_mut().ok_or("atom outside of a list")?;
                    parent.children.push(Sexpr::Atom(atom));
                }
            }
        }

        root.ok_or_else(|| "unfinished s-expression".to_string())
    }

    pub fn child(&self, keyword: &str) -> Option<&SexprNode> {
        self.lists().find(|n| n.keyword == keyword)
    }

    pub fn children_named<'a>(&'a self, keyword: &'a str) -> impl Iterator<Item = &'a SexprNode> {
        self.lists().filter(move |n| n.keyword == keyword)
    }

    pub fn lists(&self) -> impl Iterator<Item = &SexprNode> {
        self.children.iter().filter_map(|c| match c {
            Sexpr::List(node) => Some(node),
            Sexpr::Atom(_) => None,
        })
    }

    pub fn atoms(&self) -> impl Iterator<Item = &str> {
        self.children.iter().filter_map(|c| match c {
            Sexpr::Atom(atom) => Some(atom.as_str()),
            Sexpr::List(_) => None,
        })
    }

    pub fn atom(&self, index: usize) -> &str {
        self.atoms().nth(index).unwrap_or("")
    }

    pub fn has_atom(&self, value: &str) -> bool {
        self.atoms().any(|a| a == value)
    }

    pub fn number(&self, index: usize, fallback: f64) -> f64 {
        self.atom(index).parse().unwrap_or(fallback)
    }
}

type Chars<'a> = std::iter::Peekable<std::str::CharIndices<'a>>;

fn read_atom(chars: &mut Chars) -> Result<String, String> {
    while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}

    match chars.next_if(|(_, c)| *c != '(' && *c != ')') {
        Some((_, c)) => read_atom_from(c, chars),
        None => Ok(String::new()),
    }
}

fn read_atom_from(first: char, chars: &mut Chars) -> Result<String, String> {
    let mut atom = String::new();

    if first != '"' {
        atom.push(first);

        while let Some((_, c)) =
            chars.next_if(|(_, c)| !c.is_whitespace() && *c != '(' && *c != ')')
        {
            atom.push(c);
        }

        return Ok(atom);
    }

    while let Some((_, c)) = chars.next() {
        match c {
            '"' => return Ok(atom),
            '\\' => match chars.next() {
                Some((_, 'n')) => atom.push('\n'),
                Some((_, 't')) => atom.push('\t'),
                Some((_, escaped)) => atom.push(escaped),
                None => break,
            },
            _ => atom.push(c),
        }
    }

    Err("unfinished quoted string in s-expression".to_string())
}
