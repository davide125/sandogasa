---
version: "0.1.2"
level: copilot
processes:
  design: assist
  implementation: copilot
  testing: pair
  documentation: copilot
  review: assist
  deployment: copilot
---

This format is based on [AI-DECLARATION.md](https://ai-declaration.md/en/0.1.2).

## Notes

- Claude Code Opus and Fable models were used throughout; one contribution
  (#419) was written with Codex (gpt-6.3 astra)
- Changes are reviewed with Claude Code before they land, and a person
  decides whether they do
- Design mostly human-driven
- All features underwent manual testing, no commits without approval
- The logo (`assets/icon.png`) was generated with Meta AI
