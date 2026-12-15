# General behavior

- All the code must be written using English for comments, variable names, functions, logs.
- Write meaningful comments on methods and classes but do not be too verbose (use `/simplified-technical-english`).
- Never put plan IDs (decisions `D-xx`, assumptions `A-xx`, risks `R-xx`, tasks `T-xx`) in code comments or docs inside code. Explain the reason in plain words. IDs belong only in `docs/`.
- Ask me whenever the situation involves a key implementation decision.
- DO NOT commit code by yourself in any case (unless explicitly authorized).
- Even if the user uses a different language, always respond in English and use english in all the project and documentation.

# Plugins

Always use this plugins for efficiency:

- `/context-mode`
- `/caveman ultra`
- `/ponytail`

# Skills

When writing code use always this two skills:

- `/clean-code`
- `/oop-principles`
- `/simplified-technical-english` (comments and docs)

And load this ones when necessary:

- `/rust-best-practices`: when writing Rust code

This project uses `iced` as ui framework, the docs are linked in the file `./docs/inverso-development-plan.md`: follow the docs and the best practices listed here (unless the user tells you differently).

For all UI work, follow the current app design: dark only, analog photography look. Use the colors, fonts, icons, and helpers in `crates/app/src/theme.rs`, and the rules in `docs/prompts/00-conventions.md` ("UI design") and decisions D-121 to D-126 and D-131 in `docs/README.md`.
