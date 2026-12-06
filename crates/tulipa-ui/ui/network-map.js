function renderInteractiveNetworkMap(payload, geography) {
  const host = $("networkMap");
  if (!window.maplibregl) throw new Error("The local map renderer could not be loaded.");
  const run = state.selectedRun;
  const previous = state.networkInteractive;
  const camera = previous?.run === run ? { center: previous.map.getCenter(), zoom: previous.map.getZoom(), bearing: previous.map.getBearing(), pitch: previous.map.getPitch() } : null;
  previous?.destroy();
  host.className = "network-map network-interactive";
  host.innerHTML = `<div class="energy-map-canvas"></div><div class="energy-map-tools"><label class="energy-node-search"><i data-lucide="search"></i><select aria-label="Find a network node"><option value="">Find a node</option></select></label><label class="energy-layer-select"><i data-lucide="layers"></i><select aria-label="Energy overlay"><option value="none">Network only</option><option value="demand">Electricity demand</option><option value="generation">Renewable generation</option><option value="capacity">Renewable capacity</option></select></label><button type="button" data-map-action="labels" title="Toggle node labels" aria-label="Toggle node labels" aria-pressed="true"><i data-lucide="tags"></i></button><button type="button" data-map-action="fit" title="Fit network" aria-label="Fit network"><i data-lucide="scan"></i></button><button type="button" data-map-action="expand" title="Expand map" aria-label="Expand map" aria-pressed="false"><i data-lucide="maximize"></i></button></div><div class="energy-overlay-legend" hidden></div><div class="energy-map-status" role="status"></div>`;
  const mode = $("networkMapMode").value;
  host.classList.toggle("network-night", mode === "dark");
  const attribution = mode === "osm" ? '&copy; <a href="https://www.openstreetmap.org/copyright" target="_blank" rel="noopener">OpenStreetMap contributors</a>' : 'Tiles &copy; Esri, HERE, Garmin';
  const style = {
    version: 8,
    sources: mode === "conceptual" ? {} : { basemap: { type: "raster", tiles: [mapTileUrl(mode, "{z}", "{x}", "{y}")], tileSize: 256, maxzoom: MAX_TILE_ZOOM[mode], attribution } },
    layers: [{ id: "background", type: "background", paint: { "background-color": "#e9eef0" } }, ...(mode === "conceptual" ? [] : [{ id: "basemap", type: "raster", source: "basemap", paint: { "raster-saturation": mode === "satellite" ? -.25 : -.7 } }])],
  };
  const map = new maplibregl.Map({ container: host.querySelector(".energy-map-canvas"), style, center: [5.3, 52.2], zoom: 6.5, maxZoom: 16, minZoom: 3, attributionControl: false, ...camera });
  map.addControl(new maplibregl.NavigationControl({ visualizePitch: true }), "top-right");
  map.addControl(new maplibregl.AttributionControl({ compact: true }), "bottom-right");
  map.addControl(new maplibregl.ScaleControl({ maxWidth: 110 }), "bottom-left");
  const links = payload.links || [];
  const metrics = [...(payload.nodeDemand || []), ...(payload.nodeVres || []), ...(payload.nodeVresCapacity || [])];
  const activeIds = new Set([...links.flatMap(link => [link.source, link.target]), ...metrics.map(row => row.id), ...(payload.externalNodes || []).filter(node => node.alwaysVisible).map(node => node.id)]);
  const points = new Map(), names = new Map(), types = new Map();
  for (const feature of geography.features) {
    const id = `CL${feature.properties.cluster_id}`;
    if (!points.has(id)) points.set(id, []);
    points.get(id).push(...flattenCoordinates(feature.geometry.coordinates));
    if (feature.properties.cluster_type === "Fixed_IC") { names.set(id, feature.properties.statnaam); types.set(id, "Industrial cluster"); }
  }
  const coordinates = new Map([...points].filter(([id]) => activeIds.has(id)).map(([id, values]) => [id, values.reduce((sum, point) => [sum[0] + point[0] / values.length, sum[1] + point[1] / values.length], [0, 0])]));
  for (const node of payload.externalNodes || []) {
    if (!activeIds.has(node.id)) continue;
    if (!Number.isFinite(Number(node.longitude)) || !Number.isFinite(Number(node.latitude))) continue;
    coordinates.set(node.id, [Number(node.longitude), Number(node.latitude)]);
    names.set(node.id, node.name); types.set(node.id, node.type);
  }
  const capacityBased = links.some(link => Number(link.capacity) > 0);
  const maximum = Math.max(1, ...links.map(link => Math.max(0, Number(capacityBased ? link.capacity : link.value) || 0)));
  const maximumFlow = Math.max(1, ...links.map(link => Math.abs(Number(link.value) || 0)));
  const lanes = new Map();
  const features = links.flatMap((link, index) => {
    let source = coordinates.get(link.source), target = coordinates.get(link.target);
    if (!source || !target) return [];
    if (Number(link.value) < 0) [source, target] = [target, source];
    const key = [link.source, link.target].sort().join("|");
    const lane = lanes.get(key) || 0; lanes.set(key, lane + 1);
    const bend = .1 + lane * .09;
    const midpoint = [(source[0] + target[0]) / 2 - (target[1] - source[1]) * bend, (source[1] + target[1]) / 2 + (target[0] - source[0]) * bend];
    const path = Array.from({ length: 33 }, (_, step) => {
      const fraction = step / 32, inverse = 1 - fraction;
      return [0, 1].map(axis => inverse * inverse * source[axis] + 2 * inverse * fraction * midpoint[axis] + fraction * fraction * target[axis]);
    });
    return [{ type: "Feature", id: index, properties: { index, source: link.source, target: link.target, color: Math.abs(Number(link.value)) > 1e-9 ? carrierColor(link.commodity) : "#708781", width: 1.5 + 5 * Math.sqrt(Math.max(0, Number(capacityBased ? link.capacity : link.value) || 0) / maximum) }, geometry: { type: "LineString", coordinates: path } }];
  });
  const collection = features => ({ type: "FeatureCollection", features });
  const bounds = new maplibregl.LngLatBounds();
  coordinates.forEach(point => bounds.extend(point));
  const fit = () => { if (!bounds.isEmpty()) map.fitBounds(bounds, { padding: { top: 90, bottom: 65, left: 65, right: 65 }, maxZoom: 8, duration: 650 }); };
  if (!camera) {
    map.fitBounds([[NETHERLANDS_MAP_BOUNDS.minX, NETHERLANDS_MAP_BOUNDS.minY], [NETHERLANDS_MAP_BOUNDS.maxX, NETHERLANDS_MAP_BOUNDS.maxY]], { padding: { top: 80, bottom: 55, left: 45, right: 45 }, maxZoom: 8, duration: 0 });
  }
  const search = host.querySelector("select");
  [...coordinates.keys()].sort((left, right) => left.localeCompare(right, undefined, { numeric: true })).forEach(id => search.add(new Option(names.has(id) ? `${id} · ${names.get(id)}` : id, id)));
  const unmapped = [...activeIds].filter(id => !coordinates.has(id)).length;
  host.querySelector(".energy-map-status").textContent = coordinates.size ? `${coordinates.size} nodes · ${features.length} corridors${unmapped ? ` · ${unmapped} unlocated` : ""}` : "No geolocated regional results";
  $("networkSelection").innerHTML = `<div><p class="eyebrow">Network</p><h3>${escapeHtml($("commoditySelect").value)} · ${escapeHtml($("networkYear").value)}</h3></div><dl><div><dt>Nodes</dt><dd>${coordinates.size}</dd></div><div><dt>Corridors</dt><dd>${features.length}</dd></div></dl>`;
  const sizeLegend = document.querySelector(".network-legend .flow-size + b");
  if (sizeLegend) sizeLegend.textContent = capacityBased ? "Width = transfer capacity" : "Width = net flow";
  const markers = new Map();
  let animation = 0, disposed = false, lastFrame = 0, phase = 0, popup = null;
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const highlight = (nodeId, flowId = null) => {
    if (!map.getLayer("corridors")) return;
    const condition = nodeId ? ["any", ["==", ["get", "source"], nodeId], ["==", ["get", "target"], nodeId]] : flowId !== null ? ["==", ["get", "index"], flowId] : true;
    map.setPaintProperty("corridors", "line-opacity", condition === true ? .75 : ["case", condition, 1, .12]);
    map.setFilter("corridor-selection", condition === true ? ["==", ["get", "index"], -1] : condition);
    markers.forEach((marker, id) => marker.getElement().classList.toggle("selected", id === nodeId));
  };
  const selectNode = id => {
    if (!coordinates.has(id)) return;
    highlight(id); search.value = id;
    const connected = links.filter(link => link.source === id || link.target === id);
    const facts = [["Node", id], ["Type", types.get(id) || "Regional cluster"], ["Corridors", connected.length]];
    for (const row of (payload.nodeDemand || []).filter(row => row.id === id)) facts.push(["Electricity demand", `${formatNumber(row.demand, 2)} ${row.unit || ""}`]);
    for (const row of (payload.nodeVres || []).filter(row => row.id === id)) facts.push([row.category, `${formatNumber(row.generation, 2)} ${row.unit || ""}`]);
    for (const row of (payload.nodeVresCapacity || []).filter(row => row.id === id)) facts.push([`${row.category} capacity`, `${formatNumber(row.capacity, 2)} ${row.unit || ""}`]);
    showNetworkSelection(names.get(id) || id, facts);
  };
  for (const [id, coordinate] of coordinates) {
    const button = document.createElement("button");
    button.type = "button"; button.className = "energy-node";
    button.setAttribute("aria-label", `${id}: ${names.get(id) || types.get(id) || "Regional cluster"}`);
    button.title = `${id} · ${names.get(id) || types.get(id) || "Regional cluster"}`;
    button.innerHTML = `<span class="energy-node-symbol" aria-hidden="true"></span><span class="energy-node-label">${escapeHtml(id)}</span><span class="energy-node-bars" aria-hidden="true"></span>`;
    button.addEventListener("click", event => { event.stopPropagation(); selectNode(id); });
    markers.set(id, new maplibregl.Marker({ element: button, anchor: "center" }).setLngLat(coordinate).addTo(map));
  }
  const overlay = host.querySelector('[aria-label="Energy overlay"]');
  const metricColors = { "Electricity demand": "#087f78", Solar: "#e67817", "Wind Onshore": "#67b7dc", "Wind Offshore": "#1557a0" };
  const updateOverlay = () => {
    state.networkOverlay = overlay.value;
    const rows = overlay.value === "demand" ? payload.nodeDemand || [] : overlay.value === "generation" ? payload.nodeVres || [] : overlay.value === "capacity" ? payload.nodeVresCapacity || [] : [];
    const maxima = new Map();
    rows.forEach(row => { if (coordinates.has(row.id)) maxima.set(row.unit, Math.max(maxima.get(row.unit) || 0, Number(row[overlay.value]) || 0)); });
    const categories = new Set();
    markers.forEach((marker, id) => {
      const nodeRows = rows.filter(row => row.id === id && Number(row[overlay.value]) > 0);
      marker.getElement().querySelector(".energy-node-bars").innerHTML = nodeRows.map(row => {
        const category = row.category || "Electricity demand"; categories.add(category);
        const height = 5 + 47 * Math.sqrt(Number(row[overlay.value]) / maxima.get(row.unit));
        return `<span style="height:${height}px;background:${metricColors[category] || "#66757b"}"></span>`;
      }).join("");
    });
    const legend = host.querySelector(".energy-overlay-legend");
    legend.hidden = overlay.value === "none";
    legend.innerHTML = categories.size ? `<b>${escapeHtml(overlay.selectedOptions[0].textContent)} · ${escapeHtml([...maxima.keys()].join(" / "))}</b>${[...categories].map(category => `<span><i style="background:${metricColors[category] || "#66757b"}"></i>${escapeHtml(category)}</span>`).join("")}<small>Height: square-root scale, per unit</small>` : "No data for this overlay";
  };
  overlay.value = state.networkOverlay || "generation";
  overlay.addEventListener("change", updateOverlay); updateOverlay();
  const updateLabels = () => {
    const sizeScale = Math.max(.55, Math.min(1.25, 2 ** ((7 - map.getZoom()) * .1)));
    host.querySelectorAll(".energy-node-bars").forEach(element => { element.style.transform = `scale(${sizeScale})`; element.style.transformOrigin = "left bottom"; });
    host.dataset.geometryScale = String(sizeScale);
    const occupied = [...coordinates].map(([id, coordinate]) => { const point = map.project(coordinate); return { id, left: point.x - 12, right: point.x + 12, top: point.y - 12, bottom: point.y + 12 }; });
    markers.forEach((marker, id) => {
      const label = marker.getElement().querySelector(".energy-node-label");
      const point = map.project(coordinates.get(id)), halfWidth = Math.max(12, id.length * 3.2);
      const box = { id, left: point.x - halfWidth, right: point.x + halfWidth, top: point.y + 14, bottom: point.y + 28 };
      const collision = occupied.some(other => other.id !== id && box.left < other.right && box.right > other.left && box.top < other.bottom && box.bottom > other.top);
      label.style.visibility = collision && !marker.getElement().classList.contains("selected") ? "hidden" : "visible";
      if (!collision) occupied.push(box);
    });
  };
  map.on("move", updateLabels); updateLabels();
  search.addEventListener("change", () => { if (!coordinates.has(search.value)) return; selectNode(search.value); map.flyTo({ center: coordinates.get(search.value), zoom: Math.max(map.getZoom(), 8), duration: 700 }); });
  host.querySelector('[data-map-action="fit"]').addEventListener("click", () => { highlight(null); search.value = ""; fit(); });
  host.querySelector('[data-map-action="labels"]').addEventListener("click", event => {
    const hidden = host.classList.toggle("energy-labels-hidden"); state.networkLabelsHidden = hidden; event.currentTarget.setAttribute("aria-pressed", String(!hidden));
  });
  host.classList.toggle("energy-labels-hidden", !!state.networkLabelsHidden);
  host.querySelector('[data-map-action="labels"]').setAttribute("aria-pressed", String(!state.networkLabelsHidden));
  host.querySelector('[data-map-action="expand"]').addEventListener("click", event => {
    const expanded = host.classList.toggle("energy-map-expanded"); event.currentTarget.setAttribute("aria-pressed", String(expanded)); map.resize();
  });
  const escape = event => { if (event.key === "Escape") { host.classList.remove("energy-map-expanded"); host.querySelector('[data-map-action="expand"]').setAttribute("aria-pressed", "false"); map.resize(); } };
  document.addEventListener("keydown", escape);
  map.on("load", () => {
    if (disposed) return;
    map.addSource("regions", { type: "geojson", data: geography });
    map.addLayer({ id: "region-fill", type: "fill", source: "regions", paint: { "fill-color": "#7a9f94", "fill-opacity": mode === "conceptual" ? .18 : .025 } });
    map.addLayer({ id: "region-outline", type: "line", source: "regions", layout: { visibility: $("networkMunicipalities").checked ? "visible" : "none" }, paint: { "line-color": mode === "satellite" ? "#ffffff" : "#78968f", "line-width": .65, "line-opacity": .4 } });
    map.addSource("corridors", { type: "geojson", data: collection(features) });
    map.addLayer({ id: "corridor-selection", type: "line", source: "corridors", filter: ["==", ["get", "index"], -1], paint: { "line-color": "#ffffff", "line-width": ["+", ["get", "width"], 5], "line-opacity": .95 } });
    map.addLayer({ id: "corridors", type: "line", source: "corridors", layout: { "line-cap": "round", "line-join": "round" }, paint: { "line-color": ["get", "color"], "line-width": ["interpolate", ["linear"], ["zoom"], 3, ["*", ["get", "width"], 1.4], 7, ["get", "width"], 16, ["*", ["get", "width"], .55]], "line-opacity": .75 } });
    map.addLayer({ id: "corridor-hit", type: "line", source: "corridors", paint: { "line-width": 18, "line-opacity": 0 } });
    map.addSource("flow-particles", { type: "geojson", data: collection([]) });
    map.addLayer({ id: "flow-particles", type: "circle", source: "flow-particles", paint: { "circle-radius": 2.6, "circle-color": ["get", "color"], "circle-stroke-color": "#ffffff", "circle-stroke-width": 1.3 } });
    const selectFlow = feature => {
      const index = Number(feature.properties.index), link = links[index];
      highlight(null, index); search.value = "";
      showNetworkSelection(`${link.source} → ${link.target}`, [["Carrier", link.commodity], ["Net flow", `${formatNumber(link.value, 3)} ${link.unit}`], ["Transfer capacity", link.capacity == null ? "Not available" : `${formatNumber(link.capacity, 3)} ${link.capacityUnit || ""}`], [`${link.source} → ${link.target}`, `${formatNumber(link.sourceToTarget, 3)} ${link.unit}`], [`${link.target} → ${link.source}`, `${formatNumber(link.targetToSource, 3)} ${link.unit}`]]);
    };
    map.on("click", "corridor-hit", event => { if (event.features?.length) selectFlow(event.features[0]); });
    map.on("mousemove", "corridor-hit", event => {
      map.getCanvas().style.cursor = "pointer";
      const link = links[Number(event.features[0].properties.index)];
      popup?.remove();
      popup = new maplibregl.Popup({ closeButton: false, closeOnClick: false, offset: 12 }).setLngLat(event.lngLat).setHTML(`<strong>${escapeHtml(link.source)} → ${escapeHtml(link.target)}</strong><span>${escapeHtml(link.commodity)} · ${formatNumber(link.value, 2)} ${escapeHtml(link.unit)}</span>`).addTo(map);
    });
    map.on("mouseleave", "corridor-hit", () => { map.getCanvas().style.cursor = ""; popup?.remove(); });
    const animate = timestamp => {
      if (disposed) return;
      animation = requestAnimationFrame(animate);
      if (timestamp - lastFrame < 40) return;
      const elapsed = Math.min(timestamp - lastFrame, 80); lastFrame = timestamp;
      if (document.hidden || !host.offsetParent) return;
      if (!state.networkPaused && !reducedMotion) phase = (phase + elapsed / 4500) % 1;
      else if (host.dataset.particlesReady) return;
      const particles = features.flatMap(feature => {
        if (Math.abs(Number(links[feature.id].value) || 0) <= maximumFlow * 1e-4) return [];
        const path = feature.geometry.coordinates;
        return [0, 1 / 3, 2 / 3].map(offset => {
          const position = ((phase + offset) % 1) * (path.length - 1), start = Math.floor(position), fraction = position - start;
          return { type: "Feature", properties: { color: feature.properties.color }, geometry: { type: "Point", coordinates: [0, 1].map(axis => path[start][axis] + (path[start + 1][axis] - path[start][axis]) * fraction) } };
        });
      });
      map.getSource("flow-particles").setData(collection(particles)); host.dataset.particlesReady = "true";
    };
    delete host.dataset.particlesReady;
    animation = requestAnimationFrame(animate);
    host.dataset.mapReady = "true";
  });
  map.on("error", event => { host.querySelector(".energy-map-status").textContent = "Some map tiles are unavailable"; console.warn("Network map:", event.error?.message); });
  const resize = new ResizeObserver(() => map.resize()); resize.observe(host);
  state.networkInteractive = { map, run, destroy() { disposed = true; cancelAnimationFrame(animation); resize.disconnect(); document.removeEventListener("keydown", escape); popup?.remove(); markers.forEach(marker => marker.remove()); map.remove(); delete host.dataset.mapReady; } };
  renderIcons();
}