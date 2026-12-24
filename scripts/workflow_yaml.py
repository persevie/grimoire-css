"""Read the YAML subset that this repository's GitHub workflows use.

The workflow tests check parsed keys instead of literal lines, and Python has no YAML parser
in its standard library. Supported: block mappings and sequences, `- key: value` items, plain,
quoted and `[a, b]` scalars, `|`, `|-`, `>` and `>-` block scalars, and comments. Anything
else, such as anchors or flow mappings, is outside the subset; values stay strings.
"""

import re

_MAP_ITEM = re.compile(r"[A-Za-z0-9_.-]+:(?: |$)")


def load(text):
    return _Reader(text).node(0)


def _scalar(text):
    if text[:1] in ("'", '"'):
        quote = text[0]
        return text[1 : text.index(quote, 1)]
    text = re.sub(r"\s+#.*$", "", text)
    if text.startswith("[") and text.endswith("]"):
        return [_scalar(item.strip()) for item in text[1:-1].split(",") if item.strip()]
    return text


class _Reader:
    def __init__(self, text):
        self.lines = text.splitlines()
        self.index = 0

    def peek(self):
        """The indentation and text of the next line with content, or None at the end."""
        while self.index < len(self.lines):
            line = self.lines[self.index]
            text = line.strip()
            if text and not text.startswith("#"):
                return len(line) - len(line.lstrip(" ")), text
            self.index += 1
        return None

    def node(self, min_indent):
        following = self.peek()
        if following is None or following[0] < min_indent:
            return None
        indent, text = following
        return self.sequence(indent) if text.startswith("- ") else self.mapping(indent)

    def mapping(self, indent):
        result = {}
        while (following := self.peek()) and following[0] == indent and not following[1].startswith("- "):
            self.index += 1
            key, _, rest = following[1].partition(":")
            result[key.strip()] = self.value(rest.strip(), indent)
        return result

    def sequence(self, indent):
        result = []
        while (following := self.peek()) and following[0] == indent and following[1].startswith("- "):
            item = following[1][2:].strip()
            if _MAP_ITEM.match(item):
                # The item's first key starts a mapping two columns deeper.
                self.lines[self.index] = " " * (indent + 2) + item
                result.append(self.mapping(indent + 2))
            else:
                self.index += 1
                result.append(_scalar(item))
        return result

    def value(self, rest, indent):
        if rest in ("|", "|-", ">", ">-"):
            return self.block(rest, indent)
        if rest == "" or rest.startswith("#"):
            return self.node(indent + 1)
        return _scalar(rest)

    def block(self, style, indent):
        lines = []
        while self.index < len(self.lines):
            line = self.lines[self.index]
            if line.strip() and len(line) - len(line.lstrip(" ")) <= indent:
                break
            lines.append(line)
            self.index += 1
        while lines and not lines[-1].strip():
            lines.pop()
        content = [line for line in lines if line.strip()]
        margin = min(len(line) - len(line.lstrip(" ")) for line in content) if content else 0
        lines = [line[margin:] for line in lines]
        if style.startswith(">"):
            text = " ".join(line.strip() for line in lines if line.strip())
        else:
            text = "\n".join(lines)
        return text if style.endswith("-") else text + "\n"
