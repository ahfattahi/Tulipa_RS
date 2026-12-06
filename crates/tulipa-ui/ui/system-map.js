/* global cytoscape */
(() => {
  const colors = ["#087f78", "#286a9b", "#bb543c", "#7e7830", "#946277", "#497f45", "#6a7186", "#ab7131"];
  const text = (value) => value == null ? "" : String(value);
  const sector = (node) => text(node.sector || node.kind || "Auxiliary").replace(/\s+(?:CL|NS)\d+$/i, "").trim();
  const label = (node, showIds) => text(showIds ? node.asset : node.name || node.asset);

  function defaultRegion(nodes) {
    const regions = [...new Set(nodes.map((node) => node.region).filter(Boolean))]
      .sort((left, right) => left.localeCompare(right, undefined, { numeric: true }));
    return regions.find((region) => /^CL\d+$/.test(region)) || (regions.includes("NL") ? "NL" : regions[0]) || "";
  }

  function buildElements(payload, filters = {}, showIds = false) {
    let nodes = payload.nodes.filter((node) => (!filters.region || node.region === filters.region) && (!filters.sector || sector(node) === filters.sector));
    const ids = new Set(nodes.map((node) => node.asset));
    const flows = payload.flows.map((flow, index) => ({ flow, index })).filter(({ flow }) => ids.has(flow.from_asset) && ids.has(flow.to_asset) && (!filters.carrier || flow.carrier === filters.carrier));
    if (filters.carrier) {
      const connected = new Set(flows.flatMap(({ flow }) => [flow.from_asset, flow.to_asset]));
      nodes = nodes.filter((node) => connected.has(node.asset));
    }
    const sectors = [...new Set(payload.nodes.map(sector))].sort();
    const groups = new Map();
    nodes.forEach((node) => {
      const group = sector(node);
      if (!groups.has(group)) groups.set(group, []);
      groups.get(group).push(node);
    });
    const elements = [], targetWidth = Math.max(2200, Math.sqrt(nodes.length * 250 * 104 * 3.5));
    let nextX = 0, nextY = 0, rowHeight = 0;
    [...groups].sort(([left, leftMembers], [right, rightMembers]) => rightMembers.length - leftMembers.length || left.localeCompare(right)).forEach(([name, members]) => {
      members.sort((left, right) => text(left.subsector).localeCompare(text(right.subsector)) || text(left.region).localeCompare(text(right.region), undefined, { numeric: true }) || label(left, false).localeCompare(label(right, false)));
      const index = sectors.indexOf(name), parent = `group:${index}`, color = colors[index % colors.length];
      const columns = Math.max(2, Math.ceil(Math.sqrt(members.length * 104 / 250 * 2.7)));
      const width = columns * 250 + 200, height = Math.ceil(members.length / columns) * 104 + 350;
      if (nextX && nextX + width > targetWidth) { nextX = 0; nextY += rowHeight; rowHeight = 0; }
      const origin = { x: nextX, y: nextY };
      const groupWidth = Math.min(columns, members.length) * 250 - 40 + 70;
      const groupHeight = Math.ceil(members.length / columns) * 104 - 38 + 70;
      elements.push({
        data: { id: parent, label: `${name} (${members.length})`, color, width: groupWidth, height: groupHeight },
        position: { x: origin.x + (groupWidth - 280) / 2, y: origin.y + (groupHeight - 136) / 2 },
        classes: "sector", selectable: false,
      });
      members.forEach((node, position) => elements.push({
        data: { id: `asset:${node.asset}`, label: label(node, showIds), color, record: node },
        position: { x: origin.x + (position % columns) * 250, y: origin.y + Math.floor(position / columns) * 104 },
      }));
      nextX += width; rowHeight = Math.max(rowHeight, height);
    });
    flows.forEach(({ flow, index }) => elements.push({ data: { id: `flow:${index}`, source: `asset:${flow.from_asset}`, target: `asset:${flow.to_asset}`, label: text(flow.carrier || "Flow"), record: flow } }));
    return { elements, nodeCount: nodes.length, flowCount: flows.length };
  }

  function create(host, options) {
    const root = host.closest(".system-map-shell"), find = (id) => root.querySelector(`#${id}`);
    const dialog = find("systemMapDetails"), content = find("systemMapDetailBody");
    const graph = cytoscape({
      container: host, elements: [], layout: { name: "preset" }, minZoom: .006, maxZoom: 3,
      boxSelectionEnabled: false, autoungrabify: true,
      style: [
        { selector: "node", style: { shape: "round-rectangle", width: 210, height: 66, "corner-radius": 5, "background-color": "#ffffff", "border-width": 2, "border-color": "data(color)", label: "data(label)", color: "#17252b", "font-family": "Bahnschrift, sans-serif", "font-size": 12, "text-wrap": "wrap", "text-max-width": 190, "text-overflow-wrap": "anywhere", "text-valign": "center", "text-halign": "center", "min-zoomed-font-size": 5 } },
        { selector: "node", style: { "z-index-compare": "manual", "z-index": 2 } },
        { selector: ".sector", style: { shape: "rectangle", width: "data(width)", height: "data(height)", "background-opacity": 0, "border-opacity": .5, "border-width": 2, "z-index": 0, events: "no", "overlay-opacity": 0, "text-valign": "top", "text-halign": "center", "text-margin-y": -12, "font-size": 24, "font-weight": 700, "text-wrap": "ellipsis", "text-max-width": "data(width)", "min-zoomed-font-size": 0 } },
        { selector: "edge", style: { "z-index-compare": "manual", "z-index": 1 } },
        { selector: "edge", style: { width: 1.3, "line-color": "#879c98", "target-arrow-color": "#879c98", "target-arrow-shape": "triangle", "arrow-scale": .85, "curve-style": "bezier", opacity: .24, "overlay-padding": 7 } },
        { selector: ".dimmed", style: { opacity: .08 } },
        { selector: "edge.highlight", style: { opacity: 1, width: 3, "line-color": "#087f78", "target-arrow-color": "#087f78", label: "data(label)", "font-size": 11, "text-background-color": "#ffffff", "text-background-opacity": 1, "text-background-padding": 3, "text-rotation": "autorotate", "min-zoomed-font-size": 7 } },
        { selector: "node.highlight", style: { "border-width": 4, "background-color": "#eef8f5" } },
        { selector: "node:selected", style: { "border-color": "#17252b", "border-width": 5 } },
      ],
    });
    let payload = { nodes: [], flows: [] }, dataset = "", showIds = false, disposed = false, rendered = false, groupFrame = null;
    const nameById = new Map();
    const displayName = (id) => showIds ? id : nameById.get(id) || id;
    const clearHighlight = () => graph.elements().removeClass("dimmed highlight").unselect();
    const highlight = (element) => {
      graph.batch(() => {
        clearHighlight();
        const neighborhood = element.isNode() ? element.closedNeighborhood() : element.union(element.connectedNodes());
        graph.edges().addClass("dimmed");
        neighborhood.removeClass("dimmed").addClass("highlight");
        element.select();
      });
    };
    const addHeading = (title) => {
      const heading = document.createElement("h4"); heading.textContent = title; content.append(heading);
    };
    const addFields = (record) => {
      const list = document.createElement("dl"); list.className = "system-map-facts";
      Object.entries(record).filter(([key, value]) => key !== "metadata" && value != null && value !== "" && typeof value !== "object").forEach(([key, value]) => {
        const term = document.createElement("dt"), detail = document.createElement("dd");
        term.textContent = key.replaceAll("_", " "); detail.textContent = text(value);
        list.append(term, detail);
      });
      content.append(list);
    };
    function inspect(element) {
      if (!element?.length || element.hasClass("sector")) return;
      highlight(element);
      content.replaceChildren();
      const record = element.data("record");
      find("systemMapDetailKind").textContent = element.isNode() ? record.kind || "Component" : "Directed flow";
      find("systemMapDetailTitle").textContent = element.isNode() ? displayName(record.asset) : `${displayName(record.from_asset)} → ${displayName(record.to_asset)}`;
      if (element.isEdge()) {
        addFields(record);
        const endpoints = document.createElement("div"); endpoints.className = "system-map-connections";
        [record.from_asset, record.to_asset].forEach((id, index) => {
          const button = document.createElement("button"); button.type = "button";
          button.textContent = `${index ? "To" : "From"}: ${displayName(id)}`;
          button.onclick = () => inspect(graph.getElementById(`asset:${id}`)); endpoints.append(button);
        });
        content.append(endpoints);
      } else {
        addFields(record);
        (record.metadata || []).forEach((row, index) => { addHeading(record.metadata.length > 1 ? `Assumptions ${index + 1}` : "Input assumptions"); addFields(row); });
        const connections = element.connectedEdges();
        addHeading(`Connected flows (${connections.length})`);
        const list = document.createElement("div"); list.className = "system-map-connections";
        connections.forEach((edge) => {
          const flow = edge.data("record"), inbound = flow.to_asset === record.asset;
          const button = document.createElement("button"); button.type = "button";
          button.textContent = `${inbound ? "In" : "Out"} · ${flow.carrier || "Flow"} · ${displayName(inbound ? flow.from_asset : flow.to_asset)}`;
          button.onclick = () => inspect(edge); list.append(button);
        });
        content.append(list);
      }
      if (!dialog.open) dialog.showModal();
    }
    const fit = () => { if (graph.nodes().length) graph.fit(undefined, 45); };
    function render() {
      if (dialog.open) dialog.close();
      const result = buildElements(payload, { region: find("systemMapRegion").value, sector: find("systemMapSector").value, carrier: find("systemMapCarrier").value }, showIds);
      graph.batch(() => { graph.elements().remove(); graph.add(result.elements); });
      graph.layout({ name: "preset", fit: false }).run();
      rendered = true; graph.resize(); fit();
      find("systemMapStatus").textContent = `${result.nodeCount.toLocaleString()} / ${payload.nodes.length.toLocaleString()} components · ${result.flowCount.toLocaleString()} / ${payload.flows.length.toLocaleString()} flows`;
      find("systemMapEmpty").textContent = result.nodeCount ? "" : "No components match these filters.";
      find("systemMapEmpty").hidden = !!result.nodeCount;
      search();
    }
    function search() {
      const term = find("systemMapSearch").value.trim().toLowerCase(), results = find("systemMapSearchResults");
      results.replaceChildren(); results.hidden = !term;
      if (!term) return;
      const matches = graph.nodes().not(".sector").filter((node) => `${node.data("record").asset} ${node.data("record").name}`.toLowerCase().includes(term));
      const status = document.createElement("span"); status.textContent = `${matches.length} matches`; results.append(status);
      matches.slice(0, 30).forEach((node) => {
        const button = document.createElement("button"); button.type = "button";
        button.textContent = `${displayName(node.data("record").asset)} · ${node.data("record").region || "NL"}`;
        button.onclick = () => { graph.zoom(1); graph.center(node); inspect(node); results.hidden = true; };
        results.append(button);
      });
    }
    function expand(enabled) {
      root.classList.toggle("expanded", enabled);
      find("systemMapExpand").setAttribute("aria-pressed", text(enabled));
      find("systemMapExpand").title = enabled ? "Restore map size" : "Expand map";
      graph.resize();
    }
    find("systemMapClose").onclick = () => dialog.close();
    dialog.addEventListener("click", (event) => { if (event.target === dialog) dialog.close(); });
    find("systemMapZoomIn").onclick = () => graph.zoom({ level: Math.min(3, graph.zoom() * 1.4), renderedPosition: { x: graph.width() / 2, y: graph.height() / 2 } });
    find("systemMapZoomOut").onclick = () => graph.zoom({ level: Math.max(.006, graph.zoom() / 1.4), renderedPosition: { x: graph.width() / 2, y: graph.height() / 2 } });
    find("systemMapFit").onclick = () => { clearHighlight(); fit(); };
    find("systemMapExpand").onclick = () => expand(!root.classList.contains("expanded"));
    ["systemMapRegion", "systemMapSector", "systemMapCarrier"].forEach((id) => { find(id).onchange = render; });
    find("systemMapSearch").oninput = search;
    graph.on("tap", "node, edge", (event) => inspect(event.target));
    graph.on("tap", (event) => { if (event.target === graph) { clearHighlight(); find("systemMapSearchResults").hidden = true; } });
    graph.on("mouseover", "node, edge", () => { host.style.cursor = "pointer"; });
    graph.on("mouseout", "node, edge", () => { host.style.cursor = "grab"; });
    graph.on("zoom", () => {
      find("systemMapZoomLevel").textContent = `${Math.round(graph.zoom() * 100)}%`;
      if (groupFrame !== null) return;
      groupFrame = requestAnimationFrame(() => {
        groupFrame = null;
        if (disposed) return;
        const zoom = graph.zoom();
        graph.batch(() => graph.nodes(".sector").forEach((group) => group.style({
          "font-size": Math.max(24, 10 / zoom),
          "text-opacity": group.data("width") * zoom > 85 ? 1 : 0,
          "border-width": Math.max(2, .6 / zoom),
        })));
      });
    });
    const keyboard = (event) => {
      if (event.key === "Escape" && !dialog.open) { expand(false); find("systemMapSearchResults").hidden = true; clearHighlight(); }
      if (event.target !== host) return;
      if (event.key === "+" || event.key === "=") find("systemMapZoomIn").click();
      if (event.key === "-") find("systemMapZoomOut").click();
      if (event.key === "0") fit();
    };
    document.addEventListener("keydown", keyboard);
    const observer = new ResizeObserver(() => { if (!disposed && host.clientWidth && host.clientHeight) graph.resize(); });
    observer.observe(host);
    return {
      graph,
      async load(nextDataset, ids) {
        showIds = ids;
        if (nextDataset === dataset && rendered) { this.setShowIds(ids); graph.resize(); return; }
        dataset = nextDataset; rendered = false; graph.elements().remove();
        find("systemMapEmpty").hidden = false; find("systemMapEmpty").textContent = "Loading system map...";
        find("systemMapStatus").textContent = "Loading components and flows";
        try {
          const result = await options.load(nextDataset);
          if (disposed || nextDataset !== dataset || options.currentDataset() !== nextDataset) return;
          payload = result; nameById.clear();
          payload.nodes.forEach((node) => nameById.set(node.asset, node.name || node.asset));
          [["systemMapRegion", payload.nodes.map((node) => node.region).filter(Boolean), "All nodes"], ["systemMapSector", payload.nodes.map(sector), "All sectors"], ["systemMapCarrier", payload.flows.map((flow) => flow.carrier).filter(Boolean), "All carriers"]].forEach(([id, values, title]) => {
            const select = find(id); select.replaceChildren(new Option(title, ""));
            [...new Set(values)].sort((left, right) => left.localeCompare(right, undefined, { numeric: true })).forEach((value) => select.add(new Option(value, value)));
          });
          find("systemMapRegion").value = defaultRegion(payload.nodes);
          find("systemMapSearch").value = ""; render();
        } catch (error) {
          if (disposed || dataset !== nextDataset) return;
          dataset = "";
          find("systemMapStatus").textContent = "Map unavailable";
          find("systemMapEmpty").textContent = error.message;
        }
      },
      setShowIds(ids) { showIds = ids; graph.batch(() => graph.nodes().not(".sector").forEach((node) => node.data("label", label(node.data("record"), ids)))); search(); },
      destroy() { disposed = true; if (groupFrame !== null) cancelAnimationFrame(groupFrame); observer.disconnect(); document.removeEventListener("keydown", keyboard); graph.destroy(); if (dialog.open) dialog.close(); },
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { buildElements, defaultRegion };
  else window.ScenarioSystemMap = { create };
})();