use crate::symbols::{
    function_takes_limits, is_function_name, lookup_big_op, lookup_delimiter, lookup_space_em,
    lookup_symbol, map_blackboard_bold, map_calligraphic,
};

const MAX_PARSE_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MathFontStyle {
    Roman,
    Bold,
    Italic,
    Monospace,
    SansSerif,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccentKind {
    Hat,
    Bar,
    Vec,
    Tilde,
    Dot,
    Ddot,
    Overline,
    Underline,
    WideHat,
    WideTilde,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatrixKind {
    Plain,
    Parens,
    Brackets,
    Braces,
    Vertical,
    DoubleVertical,
    Cases,
    Aligned,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MathNode {
    Row(Vec<MathNode>),
    Ident(String),
    Number(String),
    Operator(String),
    Punctuation(String),
    BigOp {
        symbol: String,
        limits_default: bool,
        is_text_operator: bool,
    },
    FunctionName(String),
    Text {
        content: String,
        style: MathFontStyle,
    },
    Space(f32),
    Fraction {
        numerator: Box<MathNode>,
        denominator: Box<MathNode>,
        draw_bar: bool,
        display_override: Option<bool>,
    },
    Sqrt {
        index: Option<Box<MathNode>>,
        radicand: Box<MathNode>,
    },
    SubSup {
        base: Box<MathNode>,
        subscript: Option<Box<MathNode>>,
        superscript: Option<Box<MathNode>>,
        limits_override: Option<bool>,
    },
    Delimited {
        left: String,
        right: String,
        body: Box<MathNode>,
    },
    Accent {
        kind: AccentKind,
        base: Box<MathNode>,
    },
    OverUnder {
        base: Box<MathNode>,
        over: Option<Box<MathNode>>,
        under: Option<Box<MathNode>>,
    },
    Matrix {
        kind: MatrixKind,
        rows: Vec<Vec<MathNode>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Command(String),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Caret,
    Underscore,
    Ampersand,
    Prime,
    Char(char),
    Whitespace,
}

fn tokenize(input: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(character) = chars.next() {
        match character {
            '\\' => match chars.peek().copied() {
                Some(next_char) if next_char.is_ascii_alphabetic() => {
                    let mut command = String::new();
                    while let Some(&letter) = chars.peek() {
                        if letter.is_ascii_alphabetic() || letter == '*' {
                            command.push(letter);
                            chars.next();
                            if letter == '*' {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    tokens.push(Token::Command(command));
                }
                Some(symbol_char) => {
                    chars.next();
                    tokens.push(Token::Command(symbol_char.to_string()));
                }
                None => {}
            },
            '{' => tokens.push(Token::LBrace),
            '}' => tokens.push(Token::RBrace),
            '[' => tokens.push(Token::LBracket),
            ']' => tokens.push(Token::RBracket),
            '^' => tokens.push(Token::Caret),
            '_' => tokens.push(Token::Underscore),
            '&' => tokens.push(Token::Ampersand),
            '\'' => tokens.push(Token::Prime),
            '%' => {
                while let Some(comment_char) = chars.next() {
                    if comment_char == '\n' {
                        break;
                    }
                }
            }
            whitespace if whitespace.is_whitespace() => {
                while chars.peek().is_some_and(|next| next.is_whitespace()) {
                    chars.next();
                }
                tokens.push(Token::Whitespace);
            }
            other => tokens.push(Token::Char(other)),
        }
    }

    tokens
}

struct MathParser {
    tokens: Vec<Token>,
    cursor: usize,
    depth: usize,
}

pub(crate) fn parse_latex(input: &str) -> MathNode {
    let tokens = tokenize(input);
    let mut parser = MathParser {
        tokens,
        cursor: 0,
        depth: 0,
    };
    let nodes = parser.parse_sequence(|_| false);
    collapse_row(nodes)
}

fn collapse_row(mut nodes: Vec<MathNode>) -> MathNode {
    if nodes.len() == 1 {
        if let Some(only) = nodes.pop() {
            return only;
        }
    }
    MathNode::Row(nodes)
}

impl MathParser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.cursor)
    }

    fn next_token(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.cursor).cloned()?;
        self.cursor += 1;
        Some(token)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(Token::Whitespace)) {
            self.cursor += 1;
        }
    }

    fn parse_sequence(&mut self, stop: impl Fn(&Token) -> bool) -> Vec<MathNode> {
        if self.depth >= MAX_PARSE_DEPTH {
            return Vec::new();
        }
        self.depth += 1;
        let mut nodes = Vec::new();

        while let Some(token) = self.peek() {
            if stop(token) {
                break;
            }
            if matches!(token, Token::Whitespace) {
                self.cursor += 1;
                continue;
            }
            if matches!(token, Token::RBrace) {
                break;
            }
            if let Some(node) = self.parse_scripted_atom() {
                nodes.push(node);
            } else {
                // Ensure forward progress on unexpected token.
                self.cursor += 1;
            }
        }

        self.depth -= 1;
        nodes
    }

    fn parse_scripted_atom(&mut self) -> Option<MathNode> {
        self.skip_whitespace();
        let base = self.parse_atom()?;

        let mut subscript: Option<MathNode> = None;
        let mut superscript: Option<MathNode> = None;
        let mut prime_count = 0usize;
        let mut limits_override: Option<bool> = None;

        loop {
            self.skip_whitespace();
            match self.peek() {
                Some(Token::Command(command)) if command == "limits" => {
                    self.cursor += 1;
                    limits_override = Some(true);
                }
                Some(Token::Command(command)) if command == "nolimits" => {
                    self.cursor += 1;
                    limits_override = Some(false);
                }
                Some(Token::Prime) => {
                    self.cursor += 1;
                    prime_count += 1;
                }
                Some(Token::Underscore) => {
                    self.cursor += 1;
                    let arg = self.parse_required_arg();
                    subscript = Some(arg);
                }
                Some(Token::Caret) => {
                    self.cursor += 1;
                    let arg = self.parse_required_arg();
                    superscript = Some(arg);
                }
                _ => break,
            }
        }

        if prime_count > 0 {
            let primes = "′".repeat(prime_count);
            let prime_node = MathNode::Operator(primes);
            superscript = Some(match superscript {
                Some(existing) => MathNode::Row(vec![prime_node, existing]),
                None => prime_node,
            });
        }

        if subscript.is_some() || superscript.is_some() {
            Some(MathNode::SubSup {
                base: Box::new(base),
                subscript: subscript.map(Box::new),
                superscript: superscript.map(Box::new),
                limits_override,
            })
        } else {
            Some(base)
        }
    }

    fn parse_required_arg(&mut self) -> MathNode {
        self.skip_whitespace();
        if self.depth >= MAX_PARSE_DEPTH {
            return MathNode::Row(Vec::new());
        }
        match self.peek() {
            Some(Token::LBrace) => self.parse_brace_group(),
            Some(_) => self.parse_atom().unwrap_or_else(|| MathNode::Row(Vec::new())),
            None => MathNode::Row(Vec::new()),
        }
    }

    fn parse_brace_group(&mut self) -> MathNode {
        if !matches!(self.peek(), Some(Token::LBrace)) {
            return MathNode::Row(Vec::new());
        }
        self.cursor += 1;
        let nodes = self.parse_sequence(|token| matches!(token, Token::RBrace));
        if matches!(self.peek(), Some(Token::RBrace)) {
            self.cursor += 1;
        }
        collapse_row(nodes)
    }

    fn parse_raw_brace_text(&mut self) -> String {
        self.skip_whitespace();
        if !matches!(self.peek(), Some(Token::LBrace)) {
            return match self.next_token() {
                Some(Token::Char(character)) => character.to_string(),
                Some(Token::Command(command)) => {
                    lookup_symbol(&command).unwrap_or(&command).to_string()
                }
                _ => String::new(),
            };
        }
        self.cursor += 1;
        let mut content = String::new();
        let mut brace_depth = 1usize;

        while let Some(token) = self.next_token() {
            match token {
                Token::LBrace => {
                    brace_depth += 1;
                    content.push('{');
                }
                Token::RBrace => {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        break;
                    }
                    content.push('}');
                }
                Token::Whitespace => content.push(' '),
                Token::Char(character) => content.push(character),
                Token::LBracket => content.push('['),
                Token::RBracket => content.push(']'),
                Token::Caret => content.push('^'),
                Token::Underscore => content.push('_'),
                Token::Ampersand => content.push('&'),
                Token::Prime => content.push('\''),
                Token::Command(command) => {
                    if let Some(symbol) = lookup_symbol(&command) {
                        content.push_str(symbol);
                    } else if command == " " {
                        content.push(' ');
                    } else {
                        content.push_str(&command);
                    }
                }
            }
        }
        content
    }

    fn parse_optional_bracket_arg(&mut self) -> Option<MathNode> {
        self.skip_whitespace();
        if !matches!(self.peek(), Some(Token::LBracket)) {
            return None;
        }
        self.cursor += 1;
        let nodes = self.parse_sequence(|token| matches!(token, Token::RBracket));
        if matches!(self.peek(), Some(Token::RBracket)) {
            self.cursor += 1;
        }
        Some(collapse_row(nodes))
    }

    fn parse_delimiter_token(&mut self) -> String {
        self.skip_whitespace();
        match self.next_token() {
            Some(Token::Char('.')) => String::new(),
            Some(Token::Char(character)) => character.to_string(),
            Some(Token::LBracket) => "[".to_string(),
            Some(Token::RBracket) => "]".to_string(),
            Some(Token::Command(command)) => lookup_delimiter(&command)
                .map(ToString::to_string)
                .or_else(|| lookup_symbol(&command).map(ToString::to_string))
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn parse_atom(&mut self) -> Option<MathNode> {
        self.skip_whitespace();
        if self.depth >= MAX_PARSE_DEPTH {
            return None;
        }

        let token = self.peek()?.clone();
        match token {
            Token::LBrace => Some(self.parse_brace_group()),
            Token::RBrace => None,
            Token::LBracket => {
                self.cursor += 1;
                Some(MathNode::Punctuation("[".to_string()))
            }
            Token::RBracket => {
                self.cursor += 1;
                Some(MathNode::Punctuation("]".to_string()))
            }
            Token::Prime => {
                self.cursor += 1;
                Some(MathNode::Operator("′".to_string()))
            }
            Token::Caret | Token::Underscore => {
                // Standalone script without an explicit base attaches to an empty base.
                Some(MathNode::Row(Vec::new()))
            }
            Token::Ampersand => {
                self.cursor += 1;
                Some(MathNode::Space(0.5))
            }
            Token::Whitespace => {
                self.cursor += 1;
                self.parse_atom()
            }
            Token::Char(character) => {
                if character.is_ascii_digit() {
                    let mut number = String::new();
                    while let Some(&Token::Char(digit)) = self.peek() {
                        if digit.is_ascii_digit() || digit == '.' {
                            number.push(digit);
                            self.cursor += 1;
                        } else {
                            break;
                        }
                    }
                    Some(MathNode::Number(number))
                } else {
                    self.cursor += 1;
                    Some(classify_char(character))
                }
            }
            Token::Command(command) => {
                self.cursor += 1;
                Some(self.parse_command(&command))
            }
        }
    }

    fn parse_command(&mut self, command: &str) -> MathNode {
        match command {
            "frac" | "dfrac" | "tfrac" => {
                let numerator = self.parse_required_arg();
                let denominator = self.parse_required_arg();
                let display_override = match command {
                    "dfrac" => Some(true),
                    "tfrac" => Some(false),
                    _ => None,
                };
                MathNode::Fraction {
                    numerator: Box::new(numerator),
                    denominator: Box::new(denominator),
                    draw_bar: true,
                    display_override,
                }
            }
            "binom" | "dbinom" | "tbinom" => {
                let numerator = self.parse_required_arg();
                let denominator = self.parse_required_arg();
                let display_override = match command {
                    "dbinom" => Some(true),
                    "tbinom" => Some(false),
                    _ => None,
                };
                MathNode::Delimited {
                    left: "(".to_string(),
                    right: ")".to_string(),
                    body: Box::new(MathNode::Fraction {
                        numerator: Box::new(numerator),
                        denominator: Box::new(denominator),
                        draw_bar: false,
                        display_override,
                    }),
                }
            }
            "sqrt" => {
                let index = self.parse_optional_bracket_arg().map(Box::new);
                let radicand = self.parse_required_arg();
                MathNode::Sqrt {
                    index,
                    radicand: Box::new(radicand),
                }
            }
            "left" => {
                let left = self.parse_delimiter_token();
                let body_nodes = self.parse_sequence(|token| {
                    matches!(token, Token::Command(name) if name == "right")
                });
                let right = if matches!(self.peek(), Some(Token::Command(name)) if name == "right")
                {
                    self.cursor += 1;
                    self.parse_delimiter_token()
                } else {
                    String::new()
                };
                MathNode::Delimited {
                    left,
                    right,
                    body: Box::new(collapse_row(body_nodes)),
                }
            }
            "right" => {
                // Stray unmatched `\right`: consume its delimiter cleanly.
                let delimiter = self.parse_delimiter_token();
                if delimiter.is_empty() {
                    MathNode::Row(Vec::new())
                } else {
                    MathNode::Punctuation(delimiter)
                }
            }
            "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl"
            | "biggr" | "Biggl" | "Biggr" => {
                let delimiter = self.parse_delimiter_token();
                if delimiter.is_empty() {
                    MathNode::Row(Vec::new())
                } else {
                    MathNode::Punctuation(delimiter)
                }
            }
            "begin" => {
                let env_name = self.parse_raw_brace_text();
                self.parse_environment(env_name.trim())
            }
            "hat" => MathNode::Accent {
                kind: AccentKind::Hat,
                base: Box::new(self.parse_required_arg()),
            },
            "bar" => MathNode::Accent {
                kind: AccentKind::Bar,
                base: Box::new(self.parse_required_arg()),
            },
            "vec" => MathNode::Accent {
                kind: AccentKind::Vec,
                base: Box::new(self.parse_required_arg()),
            },
            "tilde" => MathNode::Accent {
                kind: AccentKind::Tilde,
                base: Box::new(self.parse_required_arg()),
            },
            "dot" => MathNode::Accent {
                kind: AccentKind::Dot,
                base: Box::new(self.parse_required_arg()),
            },
            "ddot" => MathNode::Accent {
                kind: AccentKind::Ddot,
                base: Box::new(self.parse_required_arg()),
            },
            "overline" => MathNode::Accent {
                kind: AccentKind::Overline,
                base: Box::new(self.parse_required_arg()),
            },
            "underline" => MathNode::Accent {
                kind: AccentKind::Underline,
                base: Box::new(self.parse_required_arg()),
            },
            "widehat" => MathNode::Accent {
                kind: AccentKind::WideHat,
                base: Box::new(self.parse_required_arg()),
            },
            "widetilde" => MathNode::Accent {
                kind: AccentKind::WideTilde,
                base: Box::new(self.parse_required_arg()),
            },
            "overset" => {
                let over = self.parse_required_arg();
                let base = self.parse_required_arg();
                MathNode::OverUnder {
                    base: Box::new(base),
                    over: Some(Box::new(over)),
                    under: None,
                }
            }
            "underset" => {
                let under = self.parse_required_arg();
                let base = self.parse_required_arg();
                MathNode::OverUnder {
                    base: Box::new(base),
                    over: None,
                    under: Some(Box::new(under)),
                }
            }
            "text" | "textrm" | "mathrm" | "mbox" | "operatorname" => {
                let content = self.parse_raw_brace_text();
                MathNode::Text {
                    content,
                    style: MathFontStyle::Roman,
                }
            }
            "mathbf" | "textbf" | "boldsymbol" | "bm" => {
                let content = self.parse_raw_brace_text();
                MathNode::Text {
                    content,
                    style: MathFontStyle::Bold,
                }
            }
            "mathit" | "textit" => {
                let content = self.parse_raw_brace_text();
                MathNode::Text {
                    content,
                    style: MathFontStyle::Italic,
                }
            }
            "mathtt" | "texttt" => {
                let content = self.parse_raw_brace_text();
                MathNode::Text {
                    content,
                    style: MathFontStyle::Monospace,
                }
            }
            "mathsf" | "textsf" => {
                let content = self.parse_raw_brace_text();
                MathNode::Text {
                    content,
                    style: MathFontStyle::SansSerif,
                }
            }
            "mathbb" => {
                let content = map_blackboard_bold(&self.parse_raw_brace_text());
                MathNode::Text {
                    content,
                    style: MathFontStyle::Roman,
                }
            }
            "mathcal" | "mathscr" => {
                let content = map_calligraphic(&self.parse_raw_brace_text());
                MathNode::Text {
                    content,
                    style: MathFontStyle::Roman,
                }
            }
            "color" | "textcolor" => {
                // Consume the color argument and render its body when `textcolor`.
                let _color_name = self.parse_raw_brace_text();
                if command == "textcolor" {
                    self.parse_required_arg()
                } else {
                    MathNode::Row(Vec::new())
                }
            }
            "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" | "limits"
            | "nolimits" | "notag" | "nonumber" => MathNode::Row(Vec::new()),
            "\\" => MathNode::Space(0.5),
            _ => {
                if let Some(space_em) = lookup_space_em(command) {
                    MathNode::Space(space_em)
                } else if let Some((symbol, limits_default)) = lookup_big_op(command) {
                    MathNode::BigOp {
                        symbol: symbol.to_string(),
                        limits_default,
                        is_text_operator: false,
                    }
                } else if is_function_name(command) {
                    if function_takes_limits(command) {
                        MathNode::BigOp {
                            symbol: command.to_string(),
                            limits_default: true,
                            is_text_operator: true,
                        }
                    } else {
                        MathNode::FunctionName(command.to_string())
                    }
                } else if let Some(delimiter) = lookup_delimiter(command) {
                    MathNode::Punctuation(delimiter.to_string())
                } else if let Some(symbol) = lookup_symbol(command) {
                    MathNode::Operator(symbol.to_string())
                } else {
                    MathNode::Text {
                        content: command.to_string(),
                        style: MathFontStyle::Roman,
                    }
                }
            }
        }
    }

    fn parse_environment(&mut self, env_name: &str) -> MathNode {
        if self.depth >= MAX_PARSE_DEPTH {
            return MathNode::Row(Vec::new());
        }
        // Consume optional alignment spec for `array` like `\begin{array}{cc}`.
        if env_name == "array" {
            let _column_spec = self.parse_raw_brace_text();
        }

        let kind = match env_name {
            "pmatrix" => MatrixKind::Parens,
            "bmatrix" => MatrixKind::Brackets,
            "Bmatrix" => MatrixKind::Braces,
            "vmatrix" => MatrixKind::Vertical,
            "Vmatrix" => MatrixKind::DoubleVertical,
            "cases" | "dcases" => MatrixKind::Cases,
            "aligned" | "align" | "align*" | "split" => MatrixKind::Aligned,
            _ => MatrixKind::Plain,
        };

        self.depth += 1;
        let mut rows: Vec<Vec<MathNode>> = Vec::new();
        let mut current_row: Vec<MathNode> = Vec::new();
        let mut current_cell: Vec<MathNode> = Vec::new();

        while let Some(token) = self.peek().cloned() {
            match token {
                Token::Command(ref name) if name == "end" => {
                    self.cursor += 1;
                    let _end_name = self.parse_raw_brace_text();
                    break;
                }
                Token::Ampersand => {
                    self.cursor += 1;
                    current_row.push(collapse_row(std::mem::take(&mut current_cell)));
                }
                Token::Command(ref name) if name == "\\" || name == "cr" => {
                    self.cursor += 1;
                    // Optional vertical spacing like `\\[4pt]`.
                    let _ = self.parse_optional_bracket_arg();
                    current_row.push(collapse_row(std::mem::take(&mut current_cell)));
                    rows.push(std::mem::take(&mut current_row));
                }
                Token::Whitespace => {
                    self.cursor += 1;
                }
                _ => {
                    if let Some(node) = self.parse_scripted_atom() {
                        current_cell.push(node);
                    } else {
                        self.cursor += 1;
                    }
                }
            }
        }

        if !current_cell.is_empty() || !current_row.is_empty() {
            current_row.push(collapse_row(current_cell));
            rows.push(current_row);
        }

        self.depth -= 1;
        MathNode::Matrix { kind, rows }
    }
}

fn classify_char(character: char) -> MathNode {
    match character {
        '-' => MathNode::Operator("−".to_string()),
        '+' | '=' | '<' | '>' | '*' => MathNode::Operator(character.to_string()),
        ',' | ';' | ':' | '!' | '/' | '(' | ')' | '|' => {
            MathNode::Punctuation(character.to_string())
        }
        other if other.is_ascii_alphabetic() => MathNode::Ident(other.to_string()),
        other => MathNode::Text {
            content: other.to_string(),
            style: MathFontStyle::Roman,
        },
    }
}
