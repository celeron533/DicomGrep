import type { ObjectDirective } from "vue";

const minimumColumnWidth = 48;
type ColumnLabels = { resize: (name: string) => string; width: (width: number) => string };
const controllers = new WeakMap<HTMLTableElement, { controller: AbortController; update: (labels: ColumnLabels) => void }>();

export const vResizableColumns: ObjectDirective<HTMLTableElement, ColumnLabels> = {
  mounted(table, binding) {
    const headers = Array.from(table.querySelectorAll<HTMLTableCellElement>("thead th"));
    const controller = new AbortController();
    const handles: HTMLElement[] = [];
    let columns: HTMLTableColElement[] = [];
    let labels = binding.value;

    function widths() {
      return headers.map(header => header.getBoundingClientRect().width);
    }

    function updateAccessibility() {
      const currentWidths = widths();
      const total = currentWidths.reduce((sum, width) => sum + width, 0);
      handles.forEach((handle, index) => {
        const width = currentWidths[index] ?? 0;
        handle.setAttribute("aria-valuenow", String(total ? Math.round(width / total * 100) : 0));
        handle.setAttribute("aria-valuetext", labels.width(Math.round(width)));
      });
    }

    function applyWidths(currentWidths: number[], index: number, requestedWidth: number) {
      const next = [...currentWidths];
      next[index] = Math.max(minimumColumnWidth, requestedWidth);
      let total = next.reduce((sum, width) => sum + width, 0);
      const available = table.parentElement?.clientWidth ?? 0;
      if (total < available && next.length > 1) {
        const neighbor = index === next.length - 1 ? index - 1 : index + 1;
        next[neighbor] = (next[neighbor] ?? 0) + available - total;
        total = available;
      }
      if (!columns.length) {
        const group = document.createElement("colgroup");
        columns = headers.map(() => {
          const column = document.createElement("col");
          group.appendChild(column);
          return column;
        });
        table.insertBefore(group, table.firstChild);
        table.style.minWidth = "0";
      }
      columns.forEach((column, i) => { column.style.width = `${next[i]}px`; });
      table.style.width = `max(100%, ${total}px)`;
      updateAccessibility();
    }

    headers.forEach((header, index) => {
      const handle = document.createElement("span");
      handle.className = "column-resizer";
      handle.tabIndex = 0;
      handle.setAttribute("role", "separator");
      handle.setAttribute("aria-orientation", "vertical");
      handle.setAttribute("aria-valuemin", "0");
      handle.setAttribute("aria-valuemax", "100");
      header.appendChild(handle);
      handles.push(handle);
      let drag: { pointerId: number; x: number; widths: number[] } | null = null;
      const options = { signal: controller.signal };

      handle.addEventListener("pointerdown", event => {
        if (event.button !== 0 || drag) return;
        drag = { pointerId: event.pointerId, x: event.clientX, widths: widths() };
        handle.setPointerCapture(event.pointerId);
        event.preventDefault();
        event.stopPropagation();
      }, options);
      handle.addEventListener("pointermove", event => {
        if (drag?.pointerId !== event.pointerId) return;
        applyWidths(drag.widths, index, (drag.widths[index] ?? 0) + event.clientX - drag.x);
      }, options);
      const endDrag = (event: PointerEvent) => {
        if (drag?.pointerId === event.pointerId) drag = null;
      };
      handle.addEventListener("pointerup", endDrag, options);
      handle.addEventListener("pointercancel", endDrag, options);
      handle.addEventListener("lostpointercapture", endDrag, options);
      handle.addEventListener("click", event => event.stopPropagation(), options);
      handle.addEventListener("focus", updateAccessibility, options);
      handle.addEventListener("keydown", event => {
        const currentWidths = widths();
        const current = currentWidths[index] ?? 0;
        let next: number;
        switch (event.key) {
          case "ArrowLeft": next = current - 10; break;
          case "ArrowRight": next = current + 10; break;
          case "Home": next = minimumColumnWidth; break;
          default: return;
        }
        applyWidths(currentWidths, index, next);
        event.preventDefault();
        event.stopPropagation();
      }, options);
    });
    const update = (nextLabels: ColumnLabels) => {
      labels = nextLabels;
      headers.forEach((header, index) => {
        const handle = handles[index]!;
        if (!header.contains(handle)) header.appendChild(handle);
        const label = labels.resize((header.textContent ?? "").replace(/[↑↓]/g, "").trim());
        handle.setAttribute("aria-label", label);
        handle.title = label;
      });
      updateAccessibility();
    };
    controllers.set(table, { controller, update });
    update(binding.value);
  },
  updated(table, binding) { controllers.get(table)?.update(binding.value); },
  beforeUnmount(table) {
    controllers.get(table)?.controller.abort();
    controllers.delete(table);
  },
};
