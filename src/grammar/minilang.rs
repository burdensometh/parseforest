use super::{Associativity, Grammar, GrammarError, Nonterminal as N, Rule, Symbol};
use crate::TokenKind as T;
use std::collections::BTreeSet;

fn n(value: N) -> Symbol {
    Symbol::Nonterminal(value)
}
fn t(value: T) -> Symbol {
    Symbol::Terminal(value)
}

pub fn minilang() -> Result<Grammar, GrammarError> {
    let rules = vec![
        Rule::new(
            "document.empty",
            N::Document,
            vec![],
            0,
            Associativity::None,
        ),
        Rule::new(
            "document.append",
            N::Document,
            vec![n(N::Document), n(N::Statement)],
            0,
            Associativity::Left,
        ),
        Rule::new(
            "statement.let",
            N::Statement,
            vec![n(N::LetStatement)],
            0,
            Associativity::None,
        ),
        Rule::new(
            "statement.expr",
            N::Statement,
            vec![n(N::ExpressionStatement)],
            0,
            Associativity::None,
        ),
        Rule::new(
            "let.complete",
            N::LetStatement,
            vec![
                t(T::Let),
                t(T::Identifier),
                t(T::Equals),
                n(N::Expression),
                t(T::Semicolon),
            ],
            0,
            Associativity::None,
        ),
        Rule::new(
            "expr.statement",
            N::ExpressionStatement,
            vec![n(N::Expression), t(T::Semicolon)],
            0,
            Associativity::None,
        ),
        Rule::new(
            "expr.identifier",
            N::Expression,
            vec![t(T::Identifier)],
            100,
            Associativity::None,
        ),
        Rule::new(
            "expr.number",
            N::Expression,
            vec![t(T::Number)],
            100,
            Associativity::None,
        ),
        Rule::new(
            "expr.group",
            N::Expression,
            vec![t(T::LeftParen), n(N::Expression), t(T::RightParen)],
            90,
            Associativity::None,
        ),
        Rule::new(
            "expr.call",
            N::Expression,
            vec![
                t(T::Identifier),
                t(T::LeftParen),
                n(N::ArgumentList),
                t(T::RightParen),
            ],
            90,
            Associativity::Left,
        ),
        Rule::new(
            "expr.add",
            N::Expression,
            vec![n(N::Expression), t(T::Plus), n(N::Expression)],
            10,
            Associativity::Left,
        ),
        Rule::new(
            "expr.subtract",
            N::Expression,
            vec![n(N::Expression), t(T::Minus), n(N::Expression)],
            10,
            Associativity::Left,
        ),
        Rule::new(
            "expr.multiply",
            N::Expression,
            vec![n(N::Expression), t(T::Star), n(N::Expression)],
            20,
            Associativity::Left,
        ),
        Rule::new(
            "expr.divide",
            N::Expression,
            vec![n(N::Expression), t(T::Slash), n(N::Expression)],
            20,
            Associativity::Left,
        ),
        Rule::new(
            "args.one",
            N::ArgumentList,
            vec![n(N::Expression)],
            0,
            Associativity::None,
        ),
        Rule::new(
            "args.append",
            N::ArgumentList,
            vec![n(N::ArgumentList), t(T::Comma), n(N::Expression)],
            0,
            Associativity::Left,
        ),
    ];
    let sync_tokens = [T::Semicolon, T::Let, T::Eof]
        .into_iter()
        .collect::<BTreeSet<_>>();
    Grammar::new("minilang", 2, N::Document, rules, sync_tokens)
}
