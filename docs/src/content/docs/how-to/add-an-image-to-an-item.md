---
title: "Add an image to an item"
---

This page describes Kairos 0.26.0.

The content of a task, a document or an ADR can show an image: a screenshot
or a diagram. You upload the image to Kairos, and the content gets a line of
markdown that shows it.

Kairos takes a png, jpeg, gif or webp file of 512 KB at most. It does not
take an SVG file. A note, an initiative, a strategy and a team page take no
uploaded image.

**Before you start:** you can edit the item.

## 1. Add the image in the web app

1. Open the item.
2. In the panel **Content**, select **Edit**.
3. Select **Markdown**. The **Write** mode does not take images.
4. Put the cursor where the image must show.
5. Paste the image from the clipboard. As an alternative, drag the image
   file onto the content.
6. Wait for the markdown. A line that starts with `![Uploading` shows at
   the cursor while the upload runs. Kairos then writes a line such as
   `![shot.png](/images/6f1c2f4e-58a0-4c6e-9d1f-0a8a3c1d2e3f)` in its place.
   You can continue to type during the upload. **Save** waits for the
   upload.
7. Select **Preview** to see the image.
8. Select **Save**.

The text in the square brackets is the text that a reader sees when the
image does not load. Change it to say what the image shows.

## 2. Add the image from a shell or as an agent

Use this procedure when you do not use the web app.

1. Upload the file:

   ```sh
   kairos images upload shot.png
   ```

   The command prints the markdown: `![shot.png](/images/<id>)`.
2. Write the markdown into the content of the item, for example with
   `kairos tasks edit`.

An agent that connects to `/mcp` with no proxy has no upload tool: it uses
the command above.

An agent in Claude Code with the Kairos plugin has the tool `upload_image`.
The file must be in the folder of the session or in a temp folder, such as
`/tmp`. The folder of the session is the folder of the project. The agent
gives the path of the file and gets the markdown. Then the agent writes the
markdown into the content with `update_item` or `edit_item`. See
[The tool of the proxy](../../reference/mcp-tools/#the-tool-of-the-proxy-upload_image).

## 3. If Kairos does not take the image

In the web app, a message above the content gives the reason. The command
and the tool give the same codes.

| The message has | The cause | What to do |
|---|---|---|
| `IMAGE_TYPE` | The file is not a png, jpeg, gif or webp image. Kairos reads the type from the file, not from its name | Save the image as a png file |
| `IMAGE_TOO_LARGE` | The file is larger than 512 KB | Make the image smaller, or crop it |
| `IMAGE_RATE_LIMITED` | You, or your agent key, uploaded the limit of images in one hour (60 by default) | Wait for the time that the message gives, then upload again |
| `IMAGE_STORE_UNAVAILABLE` | The store of the images did not answer | Try again later. If the message stays, tell an admin |

A paste of text does not upload an image. This is also true when the
clipboard has the text and a picture of the text, as a spreadsheet gives.
To add such a picture, save it as a file and drag the file onto the content.

## 4. How long Kairos keeps an image

- Kairos keeps an image while the content of an item shows it. An archived
  item keeps its images.
- Save the item in 3 days. Kairos deletes an image that no saved content
  shows 3 days after the upload.
- When you remove an image from the content, Kairos deletes it 3 days after
  the save. Put the line back and save in those 3 days to keep the image.
- An old version of an item does not keep an image. After Kairos deletes an
  image, a page that shows its line shows the words "image removed".

Each signed-in member of the organization can see an image.

## 5. Show an image from a different site

Write the markdown with the full address of the image:
`![a chart](https://example.com/chart.png)`. Kairos does not keep that
image. The browser of each reader gets it from that site.

## Related

- [Error codes](../../reference/errors/#images): the codes of the upload.
- [`kairos images upload`](../../reference/cli/#kairos-images-upload): the
  command.
- [Configuration](../../reference/configuration/#images-of-item-content):
  where the operator keeps the images.
