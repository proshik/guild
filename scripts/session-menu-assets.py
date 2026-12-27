"""Compile the local theme export and the Desktop's harness marks into Swift."""
import base64
import json
from pathlib import Path
import sys

export = json.load(sys.stdin)
measures = {item["name"]: item["value"] for item in export["measures"]}
light, dark = (export["palettes"][name]["tokens"] for name in ("Light", "Dark"))
assets = Path(__file__).resolve().parents[1] / "crates/desktop/assets/ui"


def image(name, tint=None):
    svg = (assets / f"mark-{name}.svg").read_text()
    if tint:
        svg = svg.replace("currentColor", tint)
    if "currentColor" in svg:
        raise ValueError(f"missing tint for {name}")
    return '"' + base64.b64encode(svg.encode()).decode() + '"'


print("import AppKit\nextension Palette {")
for name, token in {
    "width": "worktree_confirmation.width", "inset": "worktree_confirmation.padding",
    "gap": "worktree_confirmation.gap", "row": "worktree_confirmation.context",
    "lineHeight": "worktree_confirmation.line", "button": "worktree_confirmation.button",
    "titleGap": "worktree_confirmation.title_gap", "cardRadius": "radius.card",
    "rowRadius": "radius.row", "iconSize": "space.icon", "bodySize": "font.size.body",
    "titleSize": "font.size.card_title",
}.items():
    print(f"    var {name}: CGFloat {{ {float(measures[token])} }}")

for name, key in {
    "card": "surface.card", "raised": "surface.raised", "primary": "text.primary",
    "secondary": "text.secondary", "accent": "accent.patina", "danger": "accent.rust",
    "contrast": "surface.backdrop",
}.items():
    day = light["color.surface.card" if name == "contrast" else "color." + key]
    night = dark["color." + key]
    print(f"    var {name}: NSColor {{ color(0x{day[1:]}, 0x{night[1:]}) }}")

print("    func svg(_ name: String) -> Data? {\n        let bytes: String\n        switch name {")
for key, name in [("claude", "claude"), ("codex", "codex"), ("open_code", "opencode"),
                  ("pi", "pi"), ("shell", "terminal")]:
    if name == "claude":
        value = image(name, measures["color.brand.claude"])
    elif name == "opencode":
        value = f"dark ? {image(name)} : {image('opencode-light')}"
    elif name in ("pi", "terminal"):
        value = f"dark ? {image(name, dark['color.text.secondary'])} : {image(name, light['color.text.secondary'])}"
    else:
        value = image(name)
    print(f'        case "{key}": bytes = {value}')
print("""        default: return nil
        }
        return Data(base64Encoded: bytes)
    }
}""")
