# Images in item content

The content of a task, a document and an ADR can show an image: a screenshot or a diagram (KAIROS-A-0091). A note, an initiative and a strategy take no uploaded image.

1. Upload the file. `upload_image` is a tool of the Kairos MCP server of the plugin (`kairos mcp-proxy`). Give it the path of a png, jpeg, gif or webp file of 512 KB at most. Give an absolute path. Send no image bytes: the proxy reads the file.
2. The answer has the markdown: `![name](/images/<id>)`. The upload changes no item.
3. Write that markdown into the content yourself, with `update_item` or `edit_item`.

Kairos deletes an image that no content names after 3 days. An image in the content of an item stays, also when the item is archived.

A session with no `upload_image` tool (a connection to `/mcp` with no proxy): run `kairos images upload <file>` in a shell. It prints the same markdown.

A refusal has its reason: `IMAGE_TYPE` (not a png, jpeg, gif or webp file; an SVG file too), `IMAGE_TOO_LARGE` (over 512 KB), a path that does not exist or that is not a file.
