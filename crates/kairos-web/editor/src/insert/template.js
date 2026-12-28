// Reads the template of an item from Kairos.

const PAGE = 200;

/**
 * A function that gives the text of the template, or `null`. The template is
 * that of a document (`id`), or the one of the type of the item.
 */
export function templateReader({ request, template }) {
  if (!request || !template || (!template.id && template.itemType === 'document')) return null;
  return async () => {
    if (template.id) return (await request(`/api/templates/${template.id}`)).content;
    for (let offset = 0, total = 1; offset < total; offset += PAGE) {
      const page = await request(`/api/templates?limit=${PAGE}&offset=${offset}`);
      const found = page.items.find((one) =>
        one.item_type === template.itemType && (template.itemType !== 'task' || one.task_type === template.taskType));
      if (found) return found.content;
      total = page.total;
    }
    return null;
  };
}
