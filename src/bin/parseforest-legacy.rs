use parseforest::grammar::{encode_v1_rule_table, minilang};
use std::env;
use std::fs;

fn main() {
    let Some(path) = env::args_os().nth(1) else {
        eprintln!("usage: parseforest-legacy <output-path>");
        std::process::exit(2);
    };
    let grammar = minilang().expect("built-in grammar is valid");
    let snapshot = encode_v1_rule_table(&grammar);
    if let Err(error) = fs::write(&path, snapshot.as_bytes()) {
        eprintln!("cannot write {:?}: {error}", path);
        std::process::exit(1);
    }
    println!("wrote {} v1 rules", grammar.rules.len());
}
