# Editor (vendored)

KAIROS-T-0903: the editor of the web app. The build writes each file of this
folder, this one too. Do not change them by hand. The files are vendored so
that the build of Kairos needs no npm, and a deployment works with no internet
access.

| | |
|---|---|
| Source | `crates/kairos-web/editor` |
| Main package | `@milkdown/crepe` 7.28.0 (MIT) |
| Licences | `LICENSES.txt`: the 105 packages in the bundle |
| File | `kairos-editor-1204d5f26d6c.js`, 792187 bytes |
| SHA-256 of the file | `1204d5f26d6c8a59bd27d739d1ba6d8b6b10b967195d0fc8b42f61ebf4ff0317` |
| File | `kairos-editor-6ec5f059627d.css`, 22588 bytes |
| SHA-256 of the file | `6ec5f059627d3f3d68fee0c71838ba4d163e6dcb2eb233f655ab34cc050147b0` |

To build the files again: `angreal web editor`. To compare them with the
source: `angreal web editor --check`. The name of a file changes with its
content, because the server caches each asset as immutable. So change the
references in `crates/kairos-web/index.html` too, if it has them.
