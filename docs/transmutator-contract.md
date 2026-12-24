# Convert CSS to scrolls with `grimoire_css transmute`

`transmute` turns class rules of an existing stylesheet into scrolls: one
scroll per class, with one spell per declaration. A page keeps its class names,
and the build writes the CSS from the scrolls. The command prints JSON in the
format of an external scroll file and changes no file unless you pass
`--output`.

```sh
grimoire_css transmute --content '.btn { padding: 8px 16px; color: white } .btn:hover { color: #eee }'
grimoire_css transmute --paths 'css/*.css' --output grimoire/config/grimoire.legacy.scrolls.json
```

| Option | Meaning |
| --- | --- |
| `--content CSS`, `-c` | Convert this CSS text. |
| `--paths GLOBS`, `-p` | Convert the files that match these comma-separated globs, relative to the current directory. |
| `--output FILE`, `-o` | Write the JSON to this file instead of stdout. |
| `--with-oneliner`, `-l` | Add `oneliner`: the spells of each scroll as one class string. |

Pass exactly one of `--content` and `--paths`. The time of the run is printed on
stderr.

## Example

`css/card.css`:

```css
.card { color: #222; max-width: 40rem; }
.card > h2 { font-size: 20px; }
```

`grimoire_css transmute --paths 'css/*.css' --output grimoire/config/grimoire.legacy.scrolls.json`
writes:

```json
{
  "scrolls": [
    {
      "name": "card",
      "spells": [
        "color:#222",
        "max-width:40rem",
        "{_>_h2}font-size:20px"
      ]
    }
  ]
}
```

A file named `grimoire/config/grimoire.<name>.scrolls.json` is loaded with the
config, so `class="card"` in a page builds `.card{color:#222;}` and the other
rules. Remove the old stylesheet from the page after you check the result.

## What is converted

- The class at the start of a selector becomes the scroll name. The rest of the
  selector becomes a braced selector: `.card > h2` gives `{_>_h2}`, `.p:hover`
  gives `{:hover}`.
- `@media`, `@supports`, `@container` and named `@layer` blocks become
  conditions: `(prefers-color-scheme:_dark)__{:focus-visible}outline:2px_solid`,
  `@supports_(display:grid)__display:grid`, `@layer_base__margin:0`.
- `!important`, custom properties (`--Brand:#f00`, with their case kept) and
  `var()` are kept. Standard property names become lowercase.
- Spaces in values become `_`, and characters that a spell would read
  differently, such as `_`, `$` or a word that looks like a Grimoire function,
  are escaped so the CSS means the same.
- Declarations keep their order in each scroll; a repeated declaration keeps
  its last place. Comments are removed. Classes that are already spells are
  skipped.

## What stops the conversion

The command converts all of its input or nothing. Keep CSS that it rejects in a
stylesheet and list that file in `shared.styles` of the config: the build then
copies it to the shared output.

- Rules of different classes whose result depends on their order in the file,
  such as `.a {color:red} .b {color:blue}` on one element. The build orders
  scrolls by its own rules, so the conversion refuses them and names both rules.
  The check counts a shorthand as the longhands that it sets, a logical
  property such as `margin-inline-start` as every physical side that it can
  set, and a vendor-prefixed property as the standard one. It counts `all` and
  properties that it does not know, such as `outline-offset`, as able to set
  any property, so it also refuses them next to unrelated rules of other classes.
- Selectors that do not start with a class, such as `div` or `#id`.
- `@keyframes`, `@import` and anonymous `@layer` blocks.
- Properties that no spell can use, such as `colr` or the old short names.
- A class that the build cannot use as a scroll name, such as `a__b`. Rename
  the class.
- In `--paths` mode, a relative URL such as `url(img/a.png)`: a scroll does not
  know the directory of the original file. Use an absolute or root-relative URL
  such as `url(/img/a.png)`. With `--content`, a relative URL is kept as it is
  and resolves against the output stylesheet.

The MCP tools that preview and import CSS use the same conversion. The import
also refuses names that the project already uses as scrolls.
