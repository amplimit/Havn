# The pages read on GitHub too; on the site (issue #484) links that leave
# docs/ point at the file in the repository, and the language line at the
# top of each page goes, as the site has its own language switch.

import re

REPO = "https://github.com/amplimit/lanting/blob/main/"
LINE = re.compile(r"^(?:\*\*English\*\* \| \[简体中文\]\([^)]*\)|\[English\]\([^)]*\) \| \*\*简体中文\*\*)\n\n?", re.M)
OUT = re.compile(r"\]\((?:\.\./){2,}([^)\s]+)\)")


def on_page_markdown(markdown: str, page: object, config: object, files: object) -> str:
    markdown = LINE.sub("", markdown, count=1)
    return OUT.sub(lambda m: f"]({REPO}{m.group(1)})", markdown)
