from pathlib import Path


def main() -> None:
    page = Path("docs/llm/overview.md")
    if not page.is_file():
        raise SystemExit("docs/llm/overview.md is missing")
    text = page.read_text(encoding="utf-8")
    if not text.startswith("# "):
        raise SystemExit("docs/llm/overview.md must start with a heading")
    if len(text.strip()) < 20:
        raise SystemExit("docs/llm/overview.md is too short")
    print("docs ok")


if __name__ == "__main__":
    main()
