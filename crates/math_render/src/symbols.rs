pub(crate) fn lookup_symbol(command: &str) -> Option<&'static str> {
    match command {
        // Lowercase Greek
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "gamma" => Some("γ"),
        "delta" => Some("δ"),
        "epsilon" => Some("ϵ"),
        "varepsilon" => Some("ε"),
        "zeta" => Some("ζ"),
        "eta" => Some("η"),
        "theta" => Some("θ"),
        "vartheta" => Some("ϑ"),
        "iota" => Some("ι"),
        "kappa" => Some("κ"),
        "varkappa" => Some("ϰ"),
        "lambda" => Some("λ"),
        "mu" => Some("μ"),
        "nu" => Some("ν"),
        "xi" => Some("ξ"),
        "omicron" => Some("ο"),
        "pi" => Some("π"),
        "varpi" => Some("ϖ"),
        "rho" => Some("ρ"),
        "varrho" => Some("ϱ"),
        "sigma" => Some("σ"),
        "varsigma" => Some("ς"),
        "tau" => Some("τ"),
        "upsilon" => Some("υ"),
        "phi" => Some("ϕ"),
        "varphi" => Some("φ"),
        "chi" => Some("χ"),
        "psi" => Some("ψ"),
        "omega" => Some("ω"),

        // Uppercase Greek
        "Gamma" => Some("Γ"),
        "Delta" => Some("Δ"),
        "Theta" => Some("Θ"),
        "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"),
        "Pi" => Some("Π"),
        "Sigma" => Some("Σ"),
        "Upsilon" => Some("Υ"),
        "Phi" => Some("Φ"),
        "Psi" => Some("Ψ"),
        "Omega" => Some("Ω"),

        // Binary operators
        "pm" => Some("±"),
        "mp" => Some("∓"),
        "times" => Some("×"),
        "div" => Some("÷"),
        "cdot" => Some("·"),
        "ast" => Some("∗"),
        "star" => Some("⋆"),
        "circ" => Some("∘"),
        "bullet" => Some("•"),
        "oplus" => Some("⊕"),
        "ominus" => Some("⊖"),
        "otimes" => Some("⊗"),
        "oslash" => Some("⊘"),
        "odot" => Some("⊙"),
        "wedge" | "land" => Some("∧"),
        "vee" | "lor" => Some("∨"),
        "cap" => Some("∩"),
        "cup" => Some("∪"),
        "sqcap" => Some("⊓"),
        "sqcup" => Some("⊔"),
        "setminus" | "smallsetminus" => Some("∖"),
        "dagger" => Some("†"),
        "ddagger" => Some("‡"),
        "triangleleft" => Some("◁"),
        "triangleright" => Some("▷"),

        // Relations
        "leq" | "le" => Some("≤"),
        "geq" | "ge" => Some("≥"),
        "leqslant" => Some("⩽"),
        "geqslant" => Some("⩾"),
        "neq" | "ne" => Some("≠"),
        "approx" => Some("≈"),
        "equiv" => Some("≡"),
        "sim" => Some("∼"),
        "simeq" => Some("≃"),
        "cong" => Some("≅"),
        "propto" => Some("∝"),
        "ll" => Some("≪"),
        "gg" => Some("≫"),
        "prec" => Some("≺"),
        "succ" => Some("≻"),
        "preceq" => Some("⪯"),
        "succeq" => Some("⪰"),
        "subset" => Some("⊂"),
        "subseteq" => Some("⊆"),
        "supset" => Some("⊃"),
        "supseteq" => Some("⊇"),
        "nsubseteq" => Some("⊈"),
        "nsupseteq" => Some("⊉"),
        "subsetneq" => Some("⊊"),
        "supsetneq" => Some("⊋"),
        "in" => Some("∈"),
        "notin" => Some("∉"),
        "ni" => Some("∋"),
        "perp" => Some("⊥"),
        "parallel" => Some("∥"),
        "mid" => Some("∣"),
        "nmid" => Some("∤"),
        "models" => Some("⊨"),
        "vdash" => Some("⊢"),
        "dashv" => Some("⊣"),
        "doteq" => Some("≐"),
        "asymp" => Some("≍"),
        "triangleq" => Some("≜"),

        // Arrows
        "to" | "rightarrow" => Some("→"),
        "leftarrow" | "gets" => Some("←"),
        "leftrightarrow" => Some("↔"),
        "Rightarrow" | "implies" => Some("⇒"),
        "Leftarrow" => Some("⇐"),
        "Leftrightarrow" | "iff" => Some("⇔"),
        "longrightarrow" => Some("⟶"),
        "longleftarrow" => Some("⟵"),
        "longleftrightarrow" => Some("⟷"),
        "Longrightarrow" => Some("⟹"),
        "Longleftarrow" => Some("⟸"),
        "Longleftrightarrow" => Some("⟺"),
        "mapsto" => Some("↦"),
        "longmapsto" => Some("⟼"),
        "hookrightarrow" => Some("↪"),
        "hookleftarrow" => Some("↩"),
        "uparrow" => Some("↑"),
        "downarrow" => Some("↓"),
        "updownarrow" => Some("↕"),
        "Uparrow" => Some("⇑"),
        "Downarrow" => Some("⇓"),
        "nearrow" => Some("↗"),
        "searrow" => Some("↘"),
        "swarrow" => Some("↙"),
        "nwarrow" => Some("↖"),

        // Logic, sets, and special symbols
        "forall" => Some("∀"),
        "exists" => Some("∃"),
        "nexists" => Some("∄"),
        "neg" | "lnot" => Some("¬"),
        "top" => Some("⊤"),
        "bot" => Some("⊥"),
        "emptyset" => Some("∅"),
        "varnothing" => Some("∅"),
        "infty" => Some("∞"),
        "partial" => Some("∂"),
        "nabla" => Some("∇"),
        "hbar" => Some("ℏ"),
        "ell" => Some("ℓ"),
        "wp" => Some("℘"),
        "Re" => Some("ℜ"),
        "Im" => Some("ℑ"),
        "aleph" => Some("ℵ"),
        "angle" => Some("∠"),
        "measuredangle" => Some("∡"),
        "triangle" => Some("△"),
        "square" | "Box" => Some("□"),
        "diamond" => Some("◇"),
        "checkmark" => Some("✓"),
        "therefore" => Some("∴"),
        "because" => Some("∵"),
        "prime" => Some("′"),
        "degree" => Some("°"),
        "%" => Some("%"),
        "$" => Some("$"),
        "&" => Some("&"),
        "#" => Some("#"),
        "_" => Some("_"),

        // Dots
        "dots" | "ldots" => Some("…"),
        "cdots" => Some("⋯"),
        "vdots" => Some("⋮"),
        "ddots" => Some("⋱"),

        _ => None,
    }
}

pub(crate) fn is_relation_or_binary_operator(symbol: &str) -> bool {
    matches!(
        symbol,
        "+" | "-"
            | "−"
            | "="
            | "<"
            | ">"
            | "±"
            | "∓"
            | "×"
            | "÷"
            | "·"
            | "∗"
            | "⋆"
            | "∘"
            | "⊕"
            | "⊖"
            | "⊗"
            | "∧"
            | "∨"
            | "∩"
            | "∪"
            | "∖"
            | "≤"
            | "≥"
            | "⩽"
            | "⩾"
            | "≠"
            | "≈"
            | "≡"
            | "∼"
            | "≃"
            | "≅"
            | "∝"
            | "≪"
            | "≫"
            | "⊂"
            | "⊆"
            | "⊃"
            | "⊇"
            | "∈"
            | "∉"
            | "∋"
            | "→"
            | "←"
            | "↔"
            | "⇒"
            | "⇐"
            | "⇔"
            | "⟶"
            | "⟵"
            | "⟷"
            | "⟹"
            | "⟸"
            | "⟺"
            | "↦"
            | "⟼"
            | "∣"
            | "∥"
            | "⊥"
            | "⊢"
            | "⊨"
    )
}

/// Returns `(unicode_symbol, limits_above_below_in_display_mode)`.
pub(crate) fn lookup_big_op(command: &str) -> Option<(&'static str, bool)> {
    match command {
        "sum" => Some(("∑", true)),
        "prod" => Some(("∏", true)),
        "coprod" => Some(("∐", true)),
        "bigcup" => Some(("⋃", true)),
        "bigcap" => Some(("⋂", true)),
        "bigsqcup" => Some(("⨆", true)),
        "bigvee" => Some(("⋁", true)),
        "bigwedge" => Some(("⋀", true)),
        "bigoplus" => Some(("⨁", true)),
        "bigotimes" => Some(("⨂", true)),
        "bigodot" => Some(("⨀", true)),
        "int" => Some(("∫", false)),
        "iint" => Some(("∬", false)),
        "iiint" => Some(("∭", false)),
        "oint" => Some(("∮", false)),
        _ => None,
    }
}

pub(crate) fn is_function_name(command: &str) -> bool {
    matches!(
        command,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "coth"
            | "log"
            | "ln"
            | "lg"
            | "exp"
            | "lim"
            | "limsup"
            | "liminf"
            | "sup"
            | "inf"
            | "max"
            | "min"
            | "arg"
            | "det"
            | "dim"
            | "gcd"
            | "hom"
            | "ker"
            | "Pr"
            | "deg"
            | "mod"
            | "bmod"
            | "sgn"
    )
}

pub(crate) fn function_takes_limits(command: &str) -> bool {
    matches!(
        command,
        "lim" | "limsup" | "liminf" | "sup" | "inf" | "max" | "min" | "det" | "gcd" | "Pr"
    )
}

pub(crate) fn lookup_space_em(command: &str) -> Option<f32> {
    match command {
        "," | "thinspace" => Some(0.167),
        ":" | "medspace" => Some(0.222),
        ";" | "thickspace" => Some(0.278),
        "!" | "negthinspace" => Some(-0.167),
        " " | "enspace" => Some(0.35),
        "quad" => Some(1.0),
        "qquad" => Some(2.0),
        _ => None,
    }
}

pub(crate) fn lookup_delimiter(command: &str) -> Option<&'static str> {
    match command {
        "{" | "lbrace" => Some("{"),
        "}" | "rbrace" => Some("}"),
        "|" | "lVert" | "rVert" | "Vert" => Some("‖"),
        "lvert" | "rvert" | "vert" => Some("|"),
        "langle" => Some("⟨"),
        "rangle" => Some("⟩"),
        "lfloor" => Some("⌊"),
        "rfloor" => Some("⌋"),
        "lceil" => Some("⌈"),
        "rceil" => Some("⌉"),
        "backslash" => Some("\\"),
        _ => None,
    }
}

pub(crate) fn map_blackboard_bold(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            'A' => '𝔸',
            'B' => '𝔹',
            'C' => 'ℂ',
            'D' => '𝔻',
            'E' => '𝔼',
            'F' => '𝔽',
            'G' => '𝔾',
            'H' => 'ℍ',
            'I' => '𝕀',
            'J' => '𝕁',
            'K' => '𝕂',
            'L' => '𝕃',
            'M' => '𝕄',
            'N' => 'ℕ',
            'O' => '𝕆',
            'P' => 'ℙ',
            'Q' => 'ℚ',
            'R' => 'ℝ',
            'S' => '𝕊',
            'T' => '𝕋',
            'U' => '𝕌',
            'V' => '𝕍',
            'W' => '𝕎',
            'X' => '𝕏',
            'Y' => '𝕐',
            'Z' => 'ℤ',
            '0' => '𝟘',
            '1' => '𝟙',
            '2' => '𝟚',
            'k' => '𝕜',
            other => other,
        })
        .collect()
}

pub(crate) fn map_calligraphic(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            'A' => '𝒜',
            'B' => 'ℬ',
            'C' => '𝒞',
            'D' => '𝒟',
            'E' => 'ℰ',
            'F' => 'ℱ',
            'G' => '𝒢',
            'H' => 'ℋ',
            'I' => 'ℐ',
            'J' => '𝒥',
            'K' => '𝒦',
            'L' => 'ℒ',
            'M' => 'ℳ',
            'N' => '𝒩',
            'O' => '𝒪',
            'P' => '𝒫',
            'Q' => '𝒬',
            'R' => 'ℛ',
            'S' => '𝒮',
            'T' => '𝒯',
            'U' => '𝒰',
            'V' => '𝒱',
            'W' => '𝒲',
            'X' => '𝒳',
            'Y' => '𝒴',
            'Z' => '𝒵',
            other => other,
        })
        .collect()
}
