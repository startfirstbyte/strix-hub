// Run from the repository root with node scripts/sync-canvas-sidebar.mjs [--check].
// Each artboard owns its sample data in a strix-sidebar comment. Render the
// real Nav at design time so the resulting HTML runs without React or a server.
import { readFile, readdir, writeFile } from "node:fs/promises";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

/* global document -- `bindWindowPreview` and `bindSidebar` are serialized into artboards and run in the browser. */

function bindWindowPreview(controls) {
  const header = controls.closest(".app-header") ?? controls;
  const icon = header.querySelector("path[data-restore]");
  const button = icon.closest("button");
  const maximizeIcon = icon.getAttribute("d");
  function setMaximized(maximized) {
    button.title = maximized ? "Restore" : "Maximize";
    button.setAttribute("aria-label", button.title);
    icon.setAttribute("d", maximized ? icon.dataset.restore : maximizeIcon);
    header.dispatchEvent(new CustomEvent("window-preview", { bubbles: true, detail: maximized }));
  }
  function toggle() {
    setMaximized(button.title === "Maximize");
  }
  button.addEventListener("click", toggle);
  header.addEventListener("dblclick", event => {
    if (event.target.matches("[data-tauri-drag-region]") || event.target.closest(".room-crumb") &&
        !event.target.closest("button, a, input, [role=button], .chip")) toggle();
  });
  if (!document.querySelector('[data-preview="win-normal"]')) return;
  document.addEventListener("click", event => {
    const choice = event.target.closest('[data-preview="win-normal"], [data-preview="win-max"]');
    if (choice) setMaximized(choice.dataset.preview === "win-max");
  });
}

function bindSidebar(nav) {
  const divider = nav.nextElementSibling;
  const header = nav.previousElementSibling;
  const toggle = header.querySelector(".nav-toggle");
  const shell = nav.parentElement;
  const body = document.createElement("div");
  body.className = "app-body";
  shell.classList.add("app-shell");
  while (header.nextElementSibling) body.append(header.nextElementSibling);
  shell.append(body);
  const roomHeader = divider.nextElementSibling?.querySelector(":scope > header:first-child");
  if (roomHeader) header.querySelector(".header-content").append(roomHeader);
  const projects = nav.querySelector(".nav-groups");
  const groups = [...projects.children];
  let pinned = groups.find(group => group.firstElementChild.textContent === "Pinned");
  if (!pinned) {
    pinned = groups[0].cloneNode(false);
    const title = groups[0].firstElementChild.cloneNode(true);
    title.firstChild.textContent = "Pinned";
    pinned.append(title);
    projects.prepend(pinned);
    groups.unshift(pinned);
  }
  const project = groups.find(group => group !== pinned);
  for (const group of groups) {
    const header = group.firstElementChild;
    header.onclick = () => header.ariaExpanded = String(header.ariaExpanded !== "true");
    for (const row of group.querySelectorAll(".nav-row")) {
      const pin = row.querySelector(".nav-pin");
      const name = row.querySelector(".nav-item").title;
      const home = group === pinned ? project : group;
      pin.onclick = () => {
        const adding = pin.ariaPressed !== "true";
        const target = adding ? pinned : home;
        target.append(row);
        target.firstElementChild.ariaExpanded = "true";
        pin.ariaPressed = String(adding);
        pin.title = (adding ? "Unpin " : "Pin ") + name;
        pin.setAttribute("aria-label", pin.title);
        pin.focus();
      };
    }
  }

  toggle.onclick = () => {
    nav.inert = !nav.inert;
    toggle.setAttribute("aria-expanded", String(!nav.inert));
    toggle.title = nav.inert ? "Expand sidebar" : "Collapse sidebar";
    toggle.setAttribute("aria-label", toggle.title);
  };

  function resize(width) {
    const max = Math.max(180, Math.min(420, nav.parentElement.clientWidth - (nav.closest("[data-sidebar-demo]") ? 7 : 327)));
    const size = Math.round(Math.max(180, Math.min(max, width)));
    nav.style.setProperty("--sidebar-width", size + "px");
    divider.setAttribute("aria-valuemax", max);
    divider.setAttribute("aria-valuenow", size);
  }
  if (nav.offsetWidth) resize(272);
  let start;
  divider.onpointerdown = event => {
    start = event.clientX - nav.offsetWidth;
    divider.setPointerCapture(event.pointerId);
  };
  divider.onpointermove = event => {
    if (divider.hasPointerCapture(event.pointerId)) resize(event.clientX - start);
  };
  divider.ondblclick = () => resize(272);
  divider.onkeydown = event => {
    if (event.key === "ArrowLeft") resize(nav.offsetWidth - 16);
    if (event.key === "ArrowRight") resize(nav.offsetWidth + 16);
  };
}

function renderSidebar(Nav, AppHeader, { active, groups, pending = {}, sticky }) {
  const rooms = Object.entries(groups).flatMap(([project, names], id) =>
    names.map(name => ({
      name, code: name, project_id: id, project, pinned: project === "Pinned",
      pending_permissions: pending[name] ?? 0,
    })));
  const view = ["connections", "lobby"].includes(active) ? { kind: active } : { kind: "room", code: active };
  const markup = renderToStaticMarkup(createElement(AppHeader, { open: true, previewWindow: true })) +
    renderToStaticMarkup(createElement(Nav, { rooms, view, open: true }));
  return markup
    .replace('class="nav"', 'class="nav chat-sidebar' + (sticky ? ' sticky' : '') + '"')
    .replace(/ style="flex-basis:[^"]*"/, "")
    .replace('class="splitter"', 'class="nav-divider"')
    .replaceAll(/(?=<div class="nav-(?:actions|groups|group|row|divider)")/g, "\n");
}

const server = await createServer({
  configFile: false, optimizeDeps: { noDiscovery: true },
  server: { middlewareMode: true, watch: null, ws: false },
});
try {
  const { default: Nav } = await server.ssrLoadModule("/src/components/navigator/Nav.tsx");
  const { default: AppHeader } = await server.ssrLoadModule("/src/components/navigator/AppHeader.tsx");
  const root = ".strix/canvas";
  const marker = /<!-- strix-sidebar (.+?) -->[\s\S]*?<!-- \/strix-sidebar -->/;
  const behavior = /<script data-strix-sidebar>[\s\S]*?<\/script>\s*/;
  const script = '<script data-strix-sidebar>\ndocument.querySelectorAll(".chat-sidebar").forEach(' + bindSidebar.toString() + ');\n' +
    'document.querySelectorAll(".window-controls").forEach(' + bindWindowPreview.toString() + ');\n</script>\n';
  for (const file of await readdir(root, { recursive: true })) {
    if (!file.endsWith(".html")) continue;
    const path = root + "/" + file;
    const source = await readFile(path, "utf8");
    const match = source.match(marker);
    if (!match) continue;
    const sidebar = renderSidebar(Nav, AppHeader, JSON.parse(match[1]));
    const controls = sidebar.match(/<div class="window-controls">.*?<\/div>/)[0];
    const output = source.replace(marker, () => '<!-- strix-sidebar ' + match[1] + ' -->\n' + sidebar + '\n<!-- /strix-sidebar -->')
      .replace(/<!-- window-controls -->[\s\S]*?<!-- \/window-controls -->/g, () => "<!-- window-controls -->" + controls + "<!-- /window-controls -->")
      .replace(behavior, "").replace("</body>", () => script + "</body>");
    if (output === source) continue;
    if (process.argv.includes("--check")) {
      console.error("Outdated sidebar in", path);
      process.exitCode = 1;
    } else {
      await writeFile(path, output);
    }
  }
} finally {
  await server.close();
}
