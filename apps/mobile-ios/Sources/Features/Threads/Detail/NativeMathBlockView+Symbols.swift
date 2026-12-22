import Foundation

/// Symbol tables of the LaTeX subset, the same entries as Android MathSymbols.kt.
enum NativeMathSymbols {
    /// Drawn italic.
    static let lowercaseGreek: [String: String] = [
        "alpha": "\u{03B1}", "beta": "\u{03B2}", "gamma": "\u{03B3}", "delta": "\u{03B4}", "epsilon": "\u{03F5}",
        "varepsilon": "\u{03B5}", "zeta": "\u{03B6}", "eta": "\u{03B7}", "theta": "\u{03B8}", "vartheta": "\u{03D1}",
        "iota": "\u{03B9}", "kappa": "\u{03BA}", "varkappa": "\u{03F0}", "lambda": "\u{03BB}", "mu": "\u{03BC}",
        "nu": "\u{03BD}", "xi": "\u{03BE}", "omicron": "\u{03BF}", "pi": "\u{03C0}", "varpi": "\u{03D6}",
        "rho": "\u{03C1}", "varrho": "\u{03F1}", "sigma": "\u{03C3}", "varsigma": "\u{03C2}", "tau": "\u{03C4}",
        "upsilon": "\u{03C5}", "phi": "\u{03D5}", "varphi": "\u{03C6}", "chi": "\u{03C7}", "psi": "\u{03C8}",
        "omega": "\u{03C9}",
    ]

    /// Drawn upright.
    static let uppercaseGreek: [String: String] = [
        "Gamma": "\u{0393}", "Delta": "\u{0394}", "Theta": "\u{0398}", "Lambda": "\u{039B}", "Xi": "\u{039E}",
        "Pi": "\u{03A0}", "Sigma": "\u{03A3}", "Upsilon": "\u{03A5}", "Phi": "\u{03A6}", "Psi": "\u{03A8}",
        "Omega": "\u{03A9}",
    ]

    /// Binary operators, relations and arrows, spaced on both sides.
    static let operators: [String: String] = [
        "pm": "\u{00B1}", "mp": "\u{2213}", "times": "\u{00D7}", "cdot": "\u{00B7}", "div": "\u{00F7}",
        "ast": "\u{2217}", "star": "\u{22C6}", "circ": "\u{2218}", "bullet": "\u{2022}", "oplus": "\u{2295}",
        "ominus": "\u{2296}", "otimes": "\u{2297}", "cup": "\u{222A}", "cap": "\u{2229}", "setminus": "\u{2216}",
        "wedge": "\u{2227}", "land": "\u{2227}", "vee": "\u{2228}", "lor": "\u{2228}", "approx": "\u{2248}",
        "neq": "\u{2260}", "ne": "\u{2260}", "leq": "\u{2264}", "le": "\u{2264}", "geq": "\u{2265}",
        "ge": "\u{2265}", "equiv": "\u{2261}", "sim": "\u{223C}", "simeq": "\u{2243}", "cong": "\u{2245}",
        "propto": "\u{221D}", "ll": "\u{226A}", "gg": "\u{226B}", "in": "\u{2208}", "notin": "\u{2209}",
        "ni": "\u{220B}", "subset": "\u{2282}", "supset": "\u{2283}", "subseteq": "\u{2286}", "supseteq": "\u{2287}",
        "perp": "\u{22A5}", "parallel": "\u{2225}", "mid": "\u{2223}", "models": "\u{22A8}", "vdash": "\u{22A2}",
        "colon": ":", "to": "\u{2192}", "rightarrow": "\u{2192}", "leftarrow": "\u{2190}", "gets": "\u{2190}",
        "leftrightarrow": "\u{2194}", "Rightarrow": "\u{21D2}", "implies": "\u{21D2}", "Leftarrow": "\u{21D0}",
        "Leftrightarrow": "\u{21D4}", "iff": "\u{21D4}", "mapsto": "\u{21A6}", "uparrow": "\u{2191}",
        "downarrow": "\u{2193}",
    ]

    /// Operators that take their limits above and below.
    static let bigOperators: [String: String] = [
        "sum": "\u{2211}", "prod": "\u{220F}", "coprod": "\u{2210}", "bigcup": "\u{22C3}", "bigcap": "\u{22C2}",
        "bigoplus": "\u{2A01}", "bigotimes": "\u{2A02}", "lim": "lim", "max": "max", "min": "min", "sup": "sup",
        "inf": "inf", "limsup": "lim sup", "liminf": "lim inf", "argmax": "arg max", "argmin": "arg min",
    ]

    /// Drawn tall, with limits at the side.
    static let integrals: [String: String] = [
        "int": "\u{222B}", "iint": "\u{222C}", "iiint": "\u{222D}", "oint": "\u{222E}",
    ]

    static let functions: Set<String> = [
        "sin", "cos", "tan", "sec", "csc", "cot", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "coth",
        "log", "ln", "exp", "det", "dim", "gcd", "hom", "ker", "deg", "arg", "Pr", "mod",
    ]

    /// Other upright symbols.
    static let symbols: [String: String] = [
        "infty": "\u{221E}", "partial": "\u{2202}", "nabla": "\u{2207}", "forall": "\u{2200}", "exists": "\u{2203}",
        "nexists": "\u{2204}", "neg": "\u{00AC}", "lnot": "\u{00AC}", "emptyset": "\u{2205}",
        "varnothing": "\u{2205}", "dots": "\u{2026}", "ldots": "\u{2026}", "cdots": "\u{22EF}", "vdots": "\u{22EE}",
        "ddots": "\u{22F1}", "angle": "\u{2220}", "triangle": "\u{25B3}", "therefore": "\u{2234}",
        "because": "\u{2235}", "hbar": "\u{210F}", "ell": "\u{2113}", "Re": "\u{211C}", "Im": "\u{2111}",
        "aleph": "\u{2135}", "degree": "\u{00B0}", "prime": "\u{2032}", "lfloor": "\u{230A}", "rfloor": "\u{230B}",
        "lceil": "\u{2308}", "rceil": "\u{2309}", "langle": "\u{27E8}", "rangle": "\u{27E9}", "lvert": "|",
        "rvert": "|", "lVert": "\u{2016}", "rVert": "\u{2016}",
    ]

    /// Widths in ems.
    static let spaces: [String: CGFloat] = [
        "quad": 1, "qquad": 2, "enspace": 0.5, "thinspace": 0.17, "medspace": 0.22, "thickspace": 0.28,
    ]

    static let blackboardBold: [Character: String] = [
        "C": "\u{2102}", "E": "\u{1D53C}", "F": "\u{1D53D}", "H": "\u{210D}", "N": "\u{2115}", "P": "\u{2119}",
        "Q": "\u{211A}", "R": "\u{211D}", "Z": "\u{2124}",
    ]

    static let environments: [String: NativeMathMatrixKind] = [
        "matrix": NativeMathMatrixKind(),
        "pmatrix": NativeMathMatrixKind(left: .leftParen, right: .rightParen),
        "bmatrix": NativeMathMatrixKind(left: .leftBracket, right: .rightBracket),
        "Bmatrix": NativeMathMatrixKind(left: .leftBrace, right: .rightBrace),
        "vmatrix": NativeMathMatrixKind(left: .pipe, right: .pipe),
        "Vmatrix": NativeMathMatrixKind(left: .doublePipe, right: .doublePipe),
        "cases": NativeMathMatrixKind(left: .leftBrace, alignsColumnsLeft: true),
        "aligned": .aligned, "align": .aligned, "align*": .aligned, "split": .aligned,
        // Centered lines.
        "gathered": NativeMathMatrixKind(), "gather": NativeMathMatrixKind(), "gather*": NativeMathMatrixKind(),
        "equation": NativeMathMatrixKind(), "equation*": NativeMathMatrixKind(),
    ]

    static let accents: [String: NativeMathAccent] = [
        "overline": .overline, "bar": .bar, "hat": .hat, "widehat": .hat, "vec": .vec,
        "tilde": .tilde, "widetilde": .tilde, "dot": .dot, "ddot": .ddot,
    ]

    static let fontCommands: [String: NativeMathTextStyle] = [
        "mathrm": .upright, "mathbf": .boldUpright, "boldsymbol": .boldUpright,
        "mathit": .italic, "mathsf": .sans, "mathtt": .mono,
        "mathcal": .calligraphic, "mathscr": .calligraphic, "mathfrak": .fraktur,
    ]

    /// The Unicode mathematical letter for an ASCII letter under "\mathcal" or "\mathfrak", nil under any other style.
    static func letter(_ character: Character, in style: NativeMathTextStyle?) -> String? {
        let start: UInt32, reserved: [Character: String]
        switch style {
        case .calligraphic: (start, reserved) = (0x1D49C, scriptLetters)
        case .fraktur: (start, reserved) = (0x1D504, frakturLetters)
        default: return nil
        }
        if let letter = reserved[character] { return letter }
        guard let code = character.asciiValue.map(UInt32.init) else { return nil }
        let offset: UInt32
        switch code {
        case 0x41...0x5A: offset = code - 0x41
        case 0x61...0x7A: offset = code - 0x61 + 26
        default: return nil
        }
        return Unicode.Scalar(start + offset).map { String(Character($0)) }
    }

    /// Letters Unicode had before the mathematical alphabets, which leave holes in them.
    private static let scriptLetters: [Character: String] = [
        "B": "\u{212C}", "E": "\u{2130}", "F": "\u{2131}", "H": "\u{210B}", "I": "\u{2110}", "L": "\u{2112}",
        "M": "\u{2133}", "R": "\u{211B}", "e": "\u{212F}", "g": "\u{210A}", "o": "\u{2134}",
    ]
    private static let frakturLetters: [Character: String] = [
        "C": "\u{212D}", "H": "\u{210C}", "I": "\u{2111}", "R": "\u{211C}", "Z": "\u{2128}",
    ]

    static let uprightLetters = Set(uppercaseGreek.values.compactMap(\.first))

    /// Symbols of the tables above typed as themselves, as in "x ≤ y", with the role of their command.
    static let typed: [Character: NativeMathNode.Role] = {
        var roles: [Character: NativeMathNode.Role] = ["\u{2212}": .spaced]
        for (table, role) in [(symbols, NativeMathNode.Role.ordinary), (integrals, .integral), (bigOperators, .big), (operators, .spaced)] {
            for glyph in table.values {
                if glyph.count == 1, let symbol = glyph.first, !symbol.isASCII { roles[symbol] = role }
            }
        }
        return roles
    }()

    /// Named delimiters after \left and \right.
    static let delimiters: [String: NativeMathDelimiter] = [
        "lfloor": .leftFloor, "rfloor": .rightFloor, "lceil": .leftCeil, "rceil": .rightCeil,
        "langle": .leftAngle, "rangle": .rightAngle, "lvert": .pipe, "rvert": .pipe,
        "lVert": .doublePipe, "rVert": .doublePipe,
    ]
}
