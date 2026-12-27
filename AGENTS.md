# pinescript

A Pine Script v5 and v6 lexer, parser, and evaluator. The shared types come from `study-core`. See [README.md](README.md) for an example.

## Rules

1. Never add source code of TradingView or a community script. Write new code and new test scripts.
2. An unsupported script feature must give a clear `Unsupported` diagnostic with a line and a column. It must never give a wrong value silently.
3. Calculate expected test values by hand, or cite the public manual. Do not copy them from the output of the code. The scripts in `tests/tradingview` are an exception, because a run on TradingView confirmed their values. If TradingView and the manual disagree, follow TradingView, and give the date in a comment.
4. Do not add a dependency on Plotwick. This crate must work in any project.

## Checks

Run these commands before each commit:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Style

- Write comments, documents, and commit messages in simple, short sentences with American English spelling. Use the active voice.
- Start each module with a `//!` comment that gives its purpose.
- Give a test a name that states the behavior.
- Use the form `type: subject` for a commit. In the body, give the reason for the change.
