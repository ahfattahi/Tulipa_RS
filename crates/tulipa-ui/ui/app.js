const state = { runs: [], selectedRun: null, overview: null, mapData: null, options: null, parameterCatalog: null, metadata: null, technologyNames: new Map(), activityNames: new Map(), technologyUnits: new Map(), activityUnits: new Map(), reviewStoichiometryAssets: new Map(), resultCache: new Map(), resultLoadSequence: 0, assetGraphSequence: 0, regionalReviewSequence: 0, showIds: false, activeJob: null, pollTimer: null, activeCampaign: null, campaignTimer: null, sensitivity: null, parameterRows: [], selectedParameterRows: new Set(), validationSequence: 0, workspace: "main", panel: "setup", networkPaused: false, network3dCleanup: null };
const runStages = [
  ["load_csv", "Load data"], ["filter_milestone_years", "Years"], ["cluster_profiles", "Cluster"], ["populate_defaults", "Defaults"],
  ["create_energy_problem", "Indices"], ["create_tulipa_model", "Model"], ["solve_model", "Solve"],
  ["save_solution", "Save"], ["complete", "Complete"],
];
const palette = ["#087f78", "#e3ad2f", "#286a9b", "#d75d42", "#77966d", "#775b8f", "#4f7cac", "#b2783c"];
const technologyCostPalette = [...palette, "#c54b71", "#4f8f6f", "#8c6d31", "#5c6f91", "#a15c38", "#467a83"];
const plotDownloads = new Map();
const csvValue = (value) => `"${String(value ?? "").replaceAll('"', '""')}"`;
function registerPlotDownload(id, rows, columns, filename) {
  plotDownloads.set(id, { rows, columns, filename: filename.replace(/[<>:"/\\|?*]+/g, "-") });
}
function downloadPlotData(graph) {
  const download = plotDownloads.get(graph.id);
  if (!download) { toast("No tabular data are available for this plot."); return; }
  downloadCsvRows(download.rows, download.columns, download.filename);
}
function downloadCsvRows(rows, columns, filename) {
  const csv = [columns.map(([, label]) => csvValue(label)).join(","), ...rows.map((row) => columns.map(([key]) => csvValue(row[key])).join(","))].join("\r\n");
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([csv], { type: "text/csv;charset=utf-8" }));
  link.download = filename;
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(link.href), 0);
}
const plotConfig = {
  responsive: true,
  displaylogo: false,
  modeBarButtonsToRemove: ["lasso2d", "select2d"],
  modeBarButtonsToAdd: [{ name: "Download tabular data (CSV)", icon: Plotly.Icons.disk, click: downloadPlotData }],
};
const plotLayout = {
  margin: { l: 72, r: 18, t: 18, b: 70 },
  separators: ".,",
  paper_bgcolor: "#ffffff",
  plot_bgcolor: "#ffffff",
  font: { family: "Bahnschrift, Arial Narrow, sans-serif", color: "#17252b", size: 12 },
  hoverlabel: { bgcolor: "#17252b", bordercolor: "#17252b", font: { color: "#fff" } },
};

const $ = (id) => document.getElementById(id);
const formatNumber = (value, digits = 1) => value == null || !Number.isFinite(Number(value)) ? "-" : Number(value).toLocaleString("en-US", { maximumFractionDigits: digits });
const modelUnit = (value, fallback = "units") => String(value || fallback).replaceAll("[", "").replaceAll("]", "");
const inferredActivityUnit = (asset) => /CO2/i.test(asset) ? "Mton_CO2" : /Electricity|Heat|Hydrogen|Gas|Fuel|Biomass|Energy/i.test(asset) ? "PJ" : "units";
const hourlyUnit = (asset) => `${modelUnit(state.activityUnits.get(asset), inferredActivityUnit(asset))}/h`;
const annualUnit = (asset) => `${modelUnit(state.activityUnits.get(asset), inferredActivityUnit(asset))}/year`;
function fallbackName(value) { return String(value || "").replace(/^(tech|act)__/, "").replaceAll("_", " "); }
function cleanName(value) {
  const id = String(value || "");
  const name = state.technologyNames.get(id) || state.activityNames.get(id) || fallbackName(id);
  const technology = state.technologyNames.has(id);
  const region = technology ? id.replace(/^tech__/, "").match(/^(CL\d+)_/)?.[1] : null;
  const regionalName = region && !String(name).startsWith(region) ? `${region} · ${name}` : name;
  return state.showIds && id ? `${regionalName} (${id.replace(/^(tech|act)__/, "")})` : regionalName;
}
const query = (path, parameters = {}) => {
  const search = new URLSearchParams(Object.entries(parameters).filter(([, value]) => value !== "" && value != null));
  return fetch(`${path}?${search}`).then(async (response) => {
    const payload = await response.json();
    if (!response.ok) throw new Error(payload.error || `Request failed (${response.status})`);
    return payload;
  });
};
function resultQuery(path, parameters = {}) {
  const key = `${path}?${new URLSearchParams(Object.entries(parameters).filter(([, value]) => value !== "" && value != null))}`;
  if (!state.resultCache.has(key)) state.resultCache.set(key, query(path, parameters).catch((error) => { state.resultCache.delete(key); throw error; }));
  return state.resultCache.get(key);
}
const postJson = (path, body = {}) => fetch(path, {
  method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
}).then(async (response) => {
  const payload = await response.json();
  if (!response.ok) throw new Error(payload.error || `Request failed (${response.status})`);
  return payload;
});
const deleteJson = (path, parameters = {}) => fetch(`${path}?${new URLSearchParams(parameters)}`, { method: "DELETE" }).then(async (response) => {
  const payload = await response.json();
  if (!response.ok) throw new Error(payload.error || `Delete failed (${response.status})`);
  return payload;
});

function toast(message) {
  $("toast").textContent = message;
  $("toast").classList.add("show");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => $("toast").classList.remove("show"), 3200);
}

function renderIcons() {
  if (window.lucide) window.lucide.createIcons({ attrs: { "stroke-width": 1.8 } });
}

function debounce(callback, delay = 180) {
  let timer;
  return (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => callback(...args), delay);
  };
}

function delegate(hostId, selector, type, handler) {
  const host = $(hostId);
  if (!host) return;
  host.addEventListener(type, (event) => {
    const target = event.target.closest(selector);
    if (target && host.contains(target)) handler(target, event);
  });
}

function showVisualizationLoading(id, label = "Loading visualization") {
  const element = $(id);
  if (!element) return;
  if (window.Plotly && element.classList.contains("js-plotly-plot")) Plotly.purge(element);
  element.classList.remove("empty", "chart-drawing", "chart-revealed");
  element.classList.add("visualization-loading");
  element.innerHTML = `<div class="visualization-loader" role="status" aria-live="polite"><span class="visualization-spinner" aria-hidden="true"></span><span>${escapeHtml(label)}</span></div>`;
}

function drawPlot(id, traces, layout, config = plotConfig) {
  const element = $(id);
  if (!element) return Promise.resolve();
  element.classList.remove("empty", "visualization-loading", "chart-revealed");
  element.classList.add("chart-drawing");
  const animatedLayout = { ...layout, transition: { duration: 520, easing: "cubic-in-out", ...(layout.transition || {}) } };
  return Plotly.react(id, traces, animatedLayout, config).then(() => {
    element.querySelectorAll(".barlayer .point, .scatterlayer .point, .pielayer .slice").forEach((mark, index) => {
      mark.style.animationDelay = `${Math.min(index, 36) * 18}ms`;
    });
    requestAnimationFrame(() => element.classList.add("chart-revealed"));
    clearTimeout(element.revealTimer);
    element.revealTimer = setTimeout(() => element.classList.remove("chart-drawing", "chart-revealed"), 1250);
  });
}

function showVisualizationError(id, message = "Could not load visualization") {
  const element = $(id);
  if (!element) return;
  element.classList.remove("visualization-loading");
  element.classList.add("empty");
  element.textContent = message;
}

function showWorkspace(workspace, panel = null) {
  state.workspace = workspace;
  const firstPanel = { main: "setup", scenario: "scenario-setup", about: "about" }[workspace];
  state.panel = panel || firstPanel;
  if (state.network3dCleanup && state.panel !== "results") { state.network3dCleanup(); state.network3dCleanup = null; }
  document.querySelectorAll(".section-button").forEach((button) => button.classList.toggle("active", button.dataset.workspace === workspace));
  document.querySelectorAll(".primary-tab").forEach((button) => {
    button.hidden = button.dataset.workspace !== workspace;
    button.classList.toggle("active", button.dataset.panel === state.panel);
  });
  document.querySelectorAll(".primary-panel").forEach((element) => element.classList.toggle("active", element.id === `panel-${state.panel}`));
  window.dispatchEvent(new Event("resize"));
  if (state.panel === "scenario-review") loadReviewSection();
  if (workspace === "scenario" && !state.parameterCatalog && $("scenarioDataset").value) loadScenarioCatalog($("scenarioDataset").value).catch((error) => toast(error.message));
}

async function loadOptions() {
  state.options = await query("/api/options");
  const datasets = state.options.datasets || [];
  const preferred = datasets.find((item) => item.sourceBacked) || datasets.find((item) => item.fullYear) || datasets[0];
  const materializedPreferred = datasets.find((item) => item.id === "regions-30nodes-full-year-all-flex-corrected") || datasets.find((item) => item.reviewable) || datasets[0];
  fillDatasetSelect("datasetSelect", datasets, preferred?.id);
  fillDatasetSelect("scenarioDataset", datasets.filter((item) => !item.sourceBacked), materializedPreferred?.id);
  fillDatasetSelect("reviewDataset", datasets.filter((item) => item.reviewable !== false), materializedPreferred?.id);
  renderReviewScenarioList();
  const solvers = state.options.solvers || [];
  const solver = solvers.find((item) => item.available) || solvers[0];
  fillSolverSelect("solverSelect", solvers, solver?.id);
  fillSolverSelect("scenarioSolver", solvers, solver?.id);
  fillSolverMethods("solveMethod", solver?.methods || []);
  fillSolverMethods("scenarioSolveMethod", solver?.methods || []);
  updateSolverDetails();
  $("runsDirPath").textContent = state.options.runsDir || "-";
  const maxThreads = Math.max(1, state.options.cpuThreads || 1);
  for (const id of ["threads", "threadsNumber"]) $(id).max = maxThreads;
  const selectedThreads = Math.min(maxThreads, 16);
  $("threads").value = selectedThreads;
  $("threadsNumber").value = selectedThreads;
  $("scenarioThreads").max = maxThreads;
  $("scenarioThreads").value = selectedThreads;
  updateDatasetDetails();
}

function fillDatasetSelect(id, datasets, selected) {
  const visible = datasets.filter((item) => !item.technical);
  const technical = datasets.filter((item) => item.technical);
  $(id).innerHTML = [
    `<optgroup label="Your input folders">${visible.filter((item) => !item.example).map((item) => `<option value="${escapeHtml(item.id)}" ${item.id === selected ? "selected" : ""}>${escapeHtml(item.name)}</option>`).join("")}</optgroup>`,
    `<optgroup label="Examples">${visible.filter((item) => item.example).map((item) => `<option value="${escapeHtml(item.id)}" ${item.id === selected ? "selected" : ""}>${escapeHtml(item.name)}</option>`).join("")}</optgroup>`,
    technical.length ? `<optgroup label="Technical and probe datasets">${technical.map((item) => `<option value="${escapeHtml(item.id)}">${escapeHtml(item.id)}</option>`).join("")}</optgroup>` : "",
  ].join("").replace(/<optgroup label="[^"]+"><\/optgroup>/g, "");
}

function renderReviewScenarioList() {
  const datasets = (state.options?.datasets || []).filter((item) => !item.technical && item.reviewable !== false);
  const selectedId = $("reviewDataset").value;
  $("reviewScenarioCount").textContent = datasets.length;
  $("reviewScenarioList").innerHTML = datasets.map((item) => `
    <button class="review-scenario-item ${item.id === selectedId ? "active" : ""}" type="button" data-review-dataset="${escapeHtml(item.id)}" title="${escapeHtml(item.description || item.name)}">
      <strong>${escapeHtml(item.name)}</strong>
      <span>${escapeHtml(item.scope || "scenario")} scenario</span>
    </button>`).join("");
  const selected = datasets.find((item) => item.id === selectedId);
  $("reviewScenarioTitle").textContent = selected?.name || "Scenario review";
  $("reviewScenarioDescription").textContent = selected?.description || "";
}

function fillSolverMethods(id, methods) {
  $(id).innerHTML = methods.map((method) => `<option value="${method.id}">${escapeHtml(method.label)}</option>`).join("");
}

function fillSolverSelect(id, solvers, selected) {
  $(id).innerHTML = solvers.map((item) => `<option value="${escapeHtml(item.id)}" ${item.id === selected ? "selected" : ""} ${item.available ? "" : "disabled"} title="${escapeHtml(item.available ? item.path || "" : item.reason || "")}">${escapeHtml(item.label)}</option>`).join("");
}

function updateSolverDetails() {
  const solver = state.options?.solvers?.find((item) => item.id === $("solverSelect").value);
  document.querySelectorAll(".gurobi-only").forEach((element) => { element.hidden = solver?.id !== "gurobi"; });
  const missing = (state.options?.solvers || []).filter((item) => !item.available).map((item) => item.label.replace(" (not installed)", ""));
  $("solverDetails").textContent = [
    solver?.path ? `Using ${solver.path}.` : solver?.id === "highs" ? "HiGHS is built into Tulipa." : "",
    missing.length ? `Not found on this computer: ${missing.join(", ")}.` : "",
  ].filter(Boolean).join(" ");
}

async function refreshDatasets(selectedId) {
  state.options = await query("/api/options");
  const datasets = state.options.datasets || [];
  const keep = selectedId || $("datasetSelect").value;
  fillDatasetSelect("datasetSelect", datasets, datasets.some((item) => item.id === keep) ? keep : datasets[0]?.id);
  fillDatasetSelect("scenarioDataset", datasets, $("scenarioDataset").value || keep);
  fillDatasetSelect("reviewDataset", datasets.filter((item) => item.reviewable !== false), $("reviewDataset").value || keep);
  renderReviewScenarioList();
  $("yearChoices").dataset.dataset = "";
  updateDatasetDetails();
}

async function addDatasetFolder() {
  try {
    const payload = await postJson("/api/datasets/add");
    if (payload.cancelled) return;
    await refreshDatasets(payload.added);
    toast("Input folder added.");
  } catch (error) { toast(error.message); }
}

async function removeDatasetFolder() {
  const dataset = $("datasetSelect").value;
  try {
    await postJson("/api/datasets/remove", { dataset });
    await refreshDatasets();
  } catch (error) { toast(error.message); }
}

async function openFolder(target = {}) {
  try { await postJson("/api/open-folder", target); } catch (error) { toast(error.message); }
}

async function changeRunsDir() {
  try {
    const settings = await postJson("/api/settings/runs-dir");
    $("runsDirPath").textContent = settings.runsDir || "-";
    if (state.options) state.options.runsDir = settings.runsDir;
    await loadRuns(true);
  } catch (error) { toast(error.message); }
}

function updateDatasetDetails() {
  const selected = state.options?.datasets?.find((item) => item.id === $("datasetSelect").value);
  if (selected && $("yearChoices").dataset.dataset !== selected.id) {
    $("yearChoices").dataset.dataset = selected.id;
    const defaultYear = selected.singleYearOnly ? Math.max(...selected.years) : null;
    $("yearChoices").innerHTML = (selected.years || []).map((year) => `<label><input type="checkbox" value="${year}" ${defaultYear === null || year === defaultYear ? "checked" : ""}><span>${year}</span></label>`).join("");
    const defaultMode = selected.fullYear ? "clustered" : "input";
    document.querySelector(`input[name="temporalMode"][value="${defaultMode}"]`).checked = true;
    $("useNativeRepStorage").checked = defaultMode === "clustered";
  }
  updateTemporalControls();
  $("removeDatasetButton").hidden = !selected || selected.example;
  $("datasetDetails").textContent = selected
    ? `${selected.description} ${selected.path ? `Folder: ${selected.path}.` : ""} Years: ${(selected.years || []).join(", ")}. ${selected.fullYear ? "Full-hourly and representative-period clustering are available." : "This dataset uses its prepared representative periods."}`
    : "Select input data or add an input folder.";
}

function selectedTemporalMode() { return document.querySelector('input[name="temporalMode"]:checked')?.value || "input"; }
function selectedSolveYears() { return [...$("yearChoices").querySelectorAll('input:checked')].map((input) => Number(input.value)); }

function updateSetupSummary() {
  const solver = $("solverSelect").selectedOptions[0]?.textContent || "Solver";
  const method = $("solveMethod").selectedOptions[0]?.textContent || "Automatic";
  const temporal = document.querySelector('input[name="temporalMode"]:checked + span')?.textContent || "Input-defined";
  const years = selectedSolveYears();
  $("setupSolverSummary").textContent = `${solver} · ${method}`;
  $("setupTemporalSummary").textContent = temporal;
  $("setupYearsSummary").textContent = years.join(", ") || "None";
  $("runModelButton").disabled = !years.length;
  $("runHint").textContent = years.length ? "The solve runs in a separate background process." : "Select at least one milestone year.";
}

function updateTemporalControls() {
  const selected = state.options?.datasets?.find((item) => item.id === $("datasetSelect").value);
  if (!selected) return;
  const selectedYears = selectedSolveYears();
  const clustered = document.querySelector('input[name="temporalMode"][value="clustered"]');
  const fullHourly = document.querySelector('input[name="temporalMode"][value="full_hourly"]');
  clustered.disabled = !selected.fullYear;
  fullHourly.disabled = !selected.fullYear;
  if (document.querySelector('input[name="temporalMode"]:checked')?.disabled) document.querySelector('input[name="temporalMode"][value="input"]').checked = true;
  const mode = selectedTemporalMode();
  $("periodSelectionHint").textContent = selected.sourceBacked
    ? "Select one milestone. Only that period is materialized to the run's DuckDB input."
    : !selected.fullYear
    ? "Select one or more periods. This dataset already contains prepared representative periods."
    : (selected.years || []).length === 1
      ? `This dataset contains one solve period: ${selected.years[0]}.`
      : "Select one or more periods. Representative-period clustering uses one selected milestone period at a time.";
  $("selectAllYears").hidden = Boolean(selected.singleYearOnly);
  $("clusteringControls").hidden = mode !== "clustered";
  $("useNativeRepStorage").disabled = mode !== "input";
  if (mode === "clustered") $("useNativeRepStorage").checked = true;
  if (mode === "full_hourly") $("useNativeRepStorage").checked = false;
  updateSetupSummary();
}

function runConfiguration() {
  return {
    dataset: $("datasetSelect").value,
    outputName: $("outputName").value,
    temporalMode: selectedTemporalMode(),
    years: selectedSolveYears(),
    representativePeriods: Number($("representativePeriodsNumber").value),
    clusteringMethod: $("clusteringMethod").value,
    clusteringDistance: $("clusteringDistance").value,
    clusteringSeed: 20260821,
    extremePeriods: Number($("extremePeriods").value),
    useNativeRepStorage: $("useNativeRepStorage").checked,
    threads: Number($("threadsNumber").value),
    solver: $("solverSelect").value,
    solveMethod: $("solveMethod").value,
    timeLimit: Number($("timeLimit").value),
    feasibilityTol: Number($("feasibilityTol").value),
    optimalityTol: Number($("optimalityTol").value),
    barConvTol: Number($("barConvTol").value),
    numericFocus: Number($("numericFocus").value),
    presolve: Number($("presolve").value),
    scaleFlag: Number($("scaleFlag").value),
    aggFill: Number($("aggFill").value),
    barHomogeneous: Number($("barHomogeneous").value),
    dualReductions: Number($("dualReductions").value),
    computeDuals: $("computeDuals").checked,
    exportCsv: $("exportCsv").checked,
  };
}

async function startRun() {
  $("runModelButton").disabled = true;
  $("runHint").textContent = "Starting the run.";
  try {
    const payload = await postJson("/api/run", runConfiguration());
    state.activeJob = payload.job;
    renderJob(payload.job);
    showWorkspace("main", "progress");
    beginPolling();
  } catch (error) {
    toast(error.message);
    $("runHint").textContent = error.message;
  } finally {
    $("runModelButton").disabled = false;
  }
}

function beginPolling() {
  clearInterval(state.pollTimer);
  state.pollTimer = setInterval(pollJob, 1000);
  pollJob();
}

async function pollJob() {
  if (!state.activeJob?.id) return;
  try {
    const job = await query(`/api/jobs/${state.activeJob.id}`);
    state.activeJob = job;
    renderJob(job);
    if (["completed", "failed", "cancelled"].includes(job.status)) {
      clearInterval(state.pollTimer);
      state.pollTimer = null;
      if (job.status === "completed") {
        await loadRuns(true);
        showWorkspace("main", "results");
        await selectRun(job.outputId);
      }
    }
  } catch (error) { toast(error.message); }
}

function renderJob(job) {
  const termination = String(job.terminationStatus || "").toUpperCase();
  const terminal = ["completed", "failed", "cancelled"].includes(job.status);
  const optimal = termination === "OPTIMAL";
  const outcomeLabel = termination || (job.status === "failed" ? "RUN FAILED" : job.status === "cancelled" ? "CANCELLED" : job.status === "completed" ? "NON-OPTIMAL" : "");
  $("jobTitle").textContent = job.outputId || "Tulipa run";
  $("jobSubtitle").textContent = `${job.dataset || "Dataset"} · ${job.stage || job.status}`;
  $("jobBadge").className = `status-badge ${job.status === "completed" ? (optimal ? "ok" : "failed") : job.status === "failed" ? "failed" : "loading"}`;
  $("jobBadge").innerHTML = `<i></i>${escapeHtml(job.status === "completed" ? outcomeLabel : job.status || "queued")}`;
  $("jobOutcome").hidden = !terminal;
  $("jobOutcome").className = `job-outcome ${optimal ? "optimal" : "non-optimal"}`;
  $("jobOutcomeStatus").textContent = outcomeLabel;
  $("jobOutcomeObjective").textContent = job.objective == null ? "" : `Objective ${formatNumber(job.objective, 3)} MEUR`;
  $("cancelRunButton").hidden = !["queued", "running"].includes(job.status);
  $("openRunResultsButton").hidden = job.status !== "completed";
  $("jobLog").textContent = (job.log || []).join("\n") || "Waiting for output from the run.";
  $("jobLog").scrollTop = $("jobLog").scrollHeight;
  const stageAliases = {
    prepare_extension_data: "cluster_profiles", configure_chp_envelope: "cluster_profiles",
    inject_annual_balances: "create_tulipa_model", inject_resource_ceilings: "create_tulipa_model",
    inject_profile_dispatch: "create_tulipa_model", inject_ev: "create_tulipa_model",
    inject_shedding: "create_tulipa_model", inject_shifting: "create_tulipa_model",
    persist_hourly_prices: "save_solution",
  };
  const normalizedStage = stageAliases[job.stage] || job.stage;
  const currentIndex = Math.max(0, runStages.findIndex(([id]) => id === normalizedStage));
  const failed = ["failed", "cancelled"].includes(job.status);
  $("stageLights").innerHTML = runStages.map((_, index) => `<span class="${failed && index === Math.max(0, currentIndex) ? "failed" : index < currentIndex || job.status === "completed" ? "done" : index === currentIndex ? "active" : ""}"></span>`).join("");
  $("stageSteps").innerHTML = runStages.map(([id, label], index) => `<div class="stage-step ${failed && index === Math.max(0, currentIndex) ? "failed" : index < currentIndex || job.status === "completed" ? "done" : index === currentIndex ? "active" : ""}" data-stage="${id}">${label}</div>`).join("");
}

async function cancelRun() {
  if (!state.activeJob?.id) return;
  try {
    state.activeJob = await postJson(`/api/jobs/${state.activeJob.id}/cancel`);
    renderJob(state.activeJob);
    clearInterval(state.pollTimer);
  } catch (error) { toast(error.message); }
}

async function openActiveJobResults() {
  if (!state.activeJob?.outputId) return;
  await selectRun(state.activeJob.outputId);
  showWorkspace("main", "results");
}

async function loadScenarioCatalog(datasetId) {
  state.parameterCatalog = await query("/api/scenario/catalog", { dataset: datasetId });
  state.parameterRows = (state.parameterCatalog.defaults || []).map((row) => ({ ...row, enabled: true }));
  state.selectedParameterRows.clear();
  await Promise.all(state.parameterRows.map((_, index) => hydrateParameterRow(index, true)));
  renderParameterTable();
  updateSamplingDesign();
}

function catalogField(id) { return state.parameterCatalog?.fields.find((field) => field.id === id); }
function fieldsForFamily(family) { return (state.parameterCatalog?.fields || []).filter((field) => field.family === family); }

async function hydrateParameterRow(index, preserveSelection = false) {
  const row = state.parameterRows[index];
  const field = catalogField(row.parameter);
  if (!field) return;
  row.family = field.family;
  row.label = field.label;
  row.entityKind = field.entityKind;
  row._selector = await query("/api/scenario/entities", { dataset: $("scenarioDataset").value, parameter: row.parameter, groupBy: row.groupBy || "", scope: row.scope || "single" });
  if (!preserveSelection) {
    if (row.scope === "single") row.entity = row._selector.entities?.[0]?.id || "";
    if (row.scope === "group") row.groupValue = row._selector.groups?.[0]?.id ?? "";
    if (!row.years && row._selector.years?.length) row.years = String(row._selector.years.at(-1));
  }
  row.subparameter = row.scope === "group" ? `${field.label}: ${row.groupValue}` : row.scope === "single" ? `${field.label}: ${row.entity}` : `${field.label}: all`;
}

function optionRows(items, selected) {
  return (items || []).map((item) => {
    const id = String(item.id), name = String(item.name || item.id);
    const label = name === id || id.includes("|||") ? name : `${name} · ${id}`;
    return `<option value="${escapeHtml(id)}" ${id === String(selected) ? "selected" : ""}>${escapeHtml(label)}</option>`;
  }).join("");
}

function renderParameterTable() {
  const families = state.parameterCatalog?.families || [];
  $("parameterTableBody").innerHTML = state.parameterRows.map((row, index) => `
    <tr class="${state.selectedParameterRows.has(index) ? "selected" : ""}" data-parameter-row="${index}">
      <td><input type="checkbox" data-row-select="${index}" ${state.selectedParameterRows.has(index) ? "checked" : ""}></td>
      <td><select data-row-field="family" data-row-index="${index}">${families.map((family) => `<option value="${escapeHtml(family)}" ${family === row.family ? "selected" : ""}>${escapeHtml(family)}</option>`).join("")}</select></td>
      <td><select data-row-field="parameter" data-row-index="${index}">${fieldsForFamily(row.family).map((item) => `<option value="${item.id}" ${item.id === row.parameter ? "selected" : ""}>${escapeHtml(item.label)}</option>`).join("")}</select></td>
      <td><select data-row-field="scope" data-row-index="${index}"><option value="all" ${row.scope === "all" ? "selected" : ""}>All rows</option><option value="group" ${row.scope === "group" ? "selected" : ""}>Metadata group</option><option value="single" ${row.scope === "single" ? "selected" : ""}>Single target</option></select></td>
      <td><select data-row-field="groupBy" data-row-index="${index}" ${row.scope === "group" ? "" : "disabled"}>${(row._selector?.groupFields || []).map((value) => `<option value="${escapeHtml(value)}" ${value === row.groupBy ? "selected" : ""}>${escapeHtml(fallbackName(value))}</option>`).join("")}</select></td>
      <td><select data-row-field="selection" data-row-index="${index}" ${row.scope === "all" ? "disabled" : ""}>${row.scope === "group" ? optionRows(row._selector?.groups, row.groupValue) : row.scope === "single" ? optionRows(row._selector?.entities, row.entity) : '<option>All matching rows</option>'}</select></td>
      <td><input data-row-field="years" data-row-index="${index}" value="${escapeHtml(row.years || "")}" placeholder="all"></td>
      <td><input data-row-field="sampleGroup" data-row-index="${index}" value="${escapeHtml(row.sampleGroup || `row_${index + 1}`)}" title="Rows with the same group share one sampled value"></td>
      <td><select data-row-field="type" data-row-index="${index}"><option value="set" ${row.type === "set" ? "selected" : ""}>set</option><option value="multiply" ${row.type === "multiply" ? "selected" : ""}>multiply</option></select></td>
      <td><input type="number" step="any" data-row-field="min" data-row-index="${index}" value="${row.min}"></td>
      <td><input type="number" step="any" data-row-field="max" data-row-index="${index}" value="${row.max}"></td>
      <td><input type="number" step="any" data-row-field="step" data-row-index="${index}" value="${Number.isFinite(Number(row.step)) ? row.step : ""}"></td>
      <td><input data-row-field="notes" data-row-index="${index}" value="${escapeHtml(row.notes || "")}"></td>
    </tr>`).join("");
  document.querySelectorAll("[data-row-select]").forEach((input) => input.addEventListener("change", () => {
    const index = Number(input.dataset.rowSelect);
    input.checked ? state.selectedParameterRows.add(index) : state.selectedParameterRows.delete(index);
    renderParameterTable();
  }));
  document.querySelectorAll("[data-row-field]").forEach((input) => input.addEventListener("change", () => updateParameterRow(input)));
}

async function updateParameterRow(input) {
  const row = state.parameterRows[Number(input.dataset.rowIndex)];
  const field = input.dataset.rowField;
  if (field === "selection") {
    row[row.scope === "group" ? "groupValue" : "entity"] = input.value;
  } else {
    row[field] = ["min", "max", "step"].includes(field) ? (input.value === "" ? "" : Number(input.value)) : input.value;
  }
  if (field === "family") {
    const definition = fieldsForFamily(input.value)[0];
    Object.assign(row, { parameter: definition.id, type: definition.defaultType, scope: definition.entityKind === "run" ? "all" : "single", groupBy: "", groupValue: "", entity: "", years: "" });
    await hydrateParameterRow(Number(input.dataset.rowIndex));
  } else if (field === "parameter") {
    const definition = catalogField(input.value);
    Object.assign(row, { type: definition.defaultType, scope: definition.entityKind === "run" ? "all" : "single", groupBy: "", groupValue: "", entity: "", years: "" });
    await hydrateParameterRow(Number(input.dataset.rowIndex));
  } else if (field === "scope") {
    if (input.value === "group") row.groupBy = row._selector?.groupFields?.[0] || "";
    await hydrateParameterRow(Number(input.dataset.rowIndex));
  } else if (field === "groupBy") {
    await hydrateParameterRow(Number(input.dataset.rowIndex));
  } else {
    const definition = catalogField(row.parameter);
    row.subparameter = row.scope === "group" ? `${definition.label}: ${row.groupValue}` : row.scope === "single" ? `${definition.label}: ${row.entity}` : `${definition.label}: all`;
  }
  if (["family", "parameter", "scope", "groupBy"].includes(field)) {
    renderParameterTable();
  }
  updateSamplingDesign();
}

async function addParameterRow() {
  const definition = state.parameterCatalog.fields.find((field) => field.id === "asset-commission.csv|investment_cost") || state.parameterCatalog.fields[0];
  state.parameterRows.push({ parameter: definition.id, family: definition.family, scope: "single", groupBy: "", groupValue: "", entity: "", years: "2050", sampleGroup: `parameter_${state.parameterRows.length + 1}`, type: definition.defaultType, min: 0.8, max: 1.2, step: 0.1, enabled: true, notes: "" });
  await hydrateParameterRow(state.parameterRows.length - 1);
  renderParameterTable();
  updateSamplingDesign();
}

function duplicateParameterRows() {
  const copies = [...state.selectedParameterRows].sort((a, b) => a - b).map((index) => ({ ...state.parameterRows[index] }));
  state.parameterRows.push(...copies);
  state.selectedParameterRows.clear();
  renderParameterTable();
  updateSamplingDesign();
}

function removeParameterRows() {
  state.parameterRows = state.parameterRows.filter((_, index) => !state.selectedParameterRows.has(index));
  state.selectedParameterRows.clear();
  renderParameterTable();
  updateSamplingDesign();
}

function saveParameterSpace() {
  const fields = ["family", "parameter", "scope", "groupBy", "groupValue", "entity", "years", "sampleGroup", "type", "min", "max", "step", "notes"];
  const quote = (value) => `"${String(value ?? "").replaceAll('"', '""')}"`;
  const csv = [fields.join(","), ...state.parameterRows.map((row) => fields.map((field) => quote(row[field])).join(","))].join("\r\n");
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([csv], { type: "text/csv" }));
  link.download = `${$("scenarioPrefix").value || "scenario-space"}-parameters.csv`;
  link.click();
  URL.revokeObjectURL(link.href);
}

async function loadParameterSpaceFile(file) {
  const parse = (line) => {
    const values = []; let value = "", quoted = false;
    for (let index = 0; index < line.length; index += 1) {
      const character = line[index];
      if (character === '"' && quoted && line[index + 1] === '"') { value += '"'; index += 1; }
      else if (character === '"') quoted = !quoted;
      else if (character === "," && !quoted) { values.push(value); value = ""; }
      else value += character;
    }
    values.push(value); return values;
  };
  const lines = (await file.text()).split(/\r?\n/).filter(Boolean);
  if (lines.length < 2) { toast("The parameter CSV has no rows."); return; }
  const headers = parse(lines[0]);
  state.parameterRows = lines.slice(1).map((line) => {
    const values = parse(line);
    return Object.fromEntries(headers.map((header, index) => [header, ["min", "max", "step"].includes(header) ? Number(values[index]) : values[index]]));
  });
  state.selectedParameterRows.clear();
  await Promise.all(state.parameterRows.map((_, index) => hydrateParameterRow(index, true)));
  renderParameterTable();
  updateSamplingDesign();
}

function campaignConfiguration() {
  const scenarioDataset = state.options?.datasets?.find((item) => item.id === $("scenarioDataset").value);
  return {
    ...runConfiguration(),
    dataset: $("scenarioDataset").value,
    temporalMode: scenarioDataset?.fullYear ? "clustered" : "input",
    years: scenarioDataset?.years || [],
    solver: $("scenarioSolver").value,
    solveMethod: $("scenarioSolveMethod").value,
    threads: Number($("scenarioThreads").value),
    outputPrefix: $("scenarioPrefix").value,
    samplingMethod: $("scenarioSamplingMethod").value,
    nVariants: Number($("scenarioVariants").value),
    seed: Number($("scenarioSeed").value),
    workers: Number($("scenarioWorkers").value),
    parameters: state.parameterRows.map((row) => ({ ...row, enabled: true })),
  };
}

async function validateScenario(showMessage = true) {
  const sequence = ++state.validationSequence;
  const result = await postJson("/api/scenario/validate", campaignConfiguration());
  if (sequence !== state.validationSequence && !showMessage) return result;
  const oversized = result.impliedSampleSize > (state.parameterCatalog?.maxSamples || 100000);
  $("parameterValidation").textContent = result.valid ? "Parameter space is valid" : result.errors.join(" · ");
  $("parameterValidation").className = result.valid ? "success-text" : "error-text";
  $("sampleSizeDisplay").textContent = result.sampleFormula || formatNumber(result.impliedSampleSize, 0);
  $("sampleSizeDisplay").className = `sample-size-display ${oversized ? "danger" : result.valid ? "safe" : "danger"}`;
  $("runCampaignButton").disabled = !result.canRun;
  $("previewScenario").disabled = !result.valid;
  if (showMessage) toast(result.valid ? "Parameter space is valid" : result.errors.join("; "));
  $("scenarioSampleSummary").textContent = result.impliedSampleSize || "-";
  return result;
}

async function previewScenario() {
  const result = await postJson("/api/scenario/preview", campaignConfiguration());
  if (!result.valid) { toast(result.errors.join("; ")); return; }
  $("parameterValidation").textContent = "Parameter space is valid";
  $("sampleSizeDisplay").textContent = result.sampleFormula;
  $("scenarioSampleSummary").textContent = result.impliedSampleSize;
  const columns = [["variant", "Variant"], ...(result.dimensions || []).map((dimension) => [dimension.key, dimension.label])];
  renderTable("scenarioPreview", result.rows, columns);
}

function updateSamplingDesign() {
  const method = $("scenarioSamplingMethod")?.selectedOptions[0]?.textContent || "Latin hypercube";
  $("scenarioMethodSummary").textContent = method;
  $("scenarioWorkerSummary").textContent = $("scenarioWorkers")?.value || "1";
  const sampling = $("scenarioSamplingMethod")?.value || "lhs";
  $("baseSamplesField").hidden = sampling === "morris" || sampling === "factorial";
  $("baseSamplesLabel").textContent = sampling === "sobol" ? "Base samples N" : "Samples N";
  $("samplingHint").textContent = sampling === "morris" ? "Morris uses 20 trajectories: 20 × (D + 1)." : sampling === "sobol" ? "Saltelli first/total-order design: N × (D + 2). Choose N as a power of two." : sampling === "factorial" ? "Factorial runs the Cartesian product of all row levels." : "LHS produces exactly N model runs.";
  const dimensions = [...new Map(state.parameterRows.map((row, index) => [row.sampleGroup || `row_${index + 1}`, row])).values()];
  const n = Math.max(1, Number($("scenarioVariants").value) || 1);
  let count = BigInt(n), formula = `N = ${n}`;
  if (sampling === "morris") {
    count = BigInt(20 * (dimensions.length + 1)); formula = `20 × (${dimensions.length} + 1) = ${count}`;
  } else if (sampling === "sobol") {
    count = BigInt(n * (dimensions.length + 2)); formula = `${n} × (${dimensions.length} + 2) = ${count}`;
  } else if (sampling === "factorial") {
    const levels = dimensions.map((row) => {
      const step = Number(row.step), minimum = Number(row.min), maximum = Number(row.max);
      return step > 0 && maximum >= minimum ? Math.ceil((maximum - minimum) / step - 1e-10) + 1 : 0;
    });
    count = levels.reduce((product, value) => product * BigInt(value), 1n); formula = `${levels.join(" × ")} = ${count}`;
  }
  const oversized = count > 100000n;
  $("sampleSizeDisplay").textContent = formula;
  $("sampleSizeDisplay").className = `sample-size-display ${oversized ? "danger" : "safe"}`;
  $("runCampaignButton").disabled = oversized;
  $("previewScenario").disabled = oversized;
  if (oversized) { $("parameterValidation").textContent = "More than 100,000 runs. Reduce ranges or increase factorial steps."; $("parameterValidation").className = "error-text"; }
  validateScenario(false).catch(() => {});
}

async function startCampaign() {
  const validation = await validateScenario(false);
  if (!validation.canRun) { toast(validation.errors.join("; ") || "Reduce the campaign below 100,000 runs."); return; }
  $("runCampaignButton").disabled = true;
  try {
    const payload = await postJson("/api/campaigns", campaignConfiguration());
    state.activeCampaign = payload.campaign;
    renderCampaign(payload.campaign);
    showWorkspace("scenario", "scenario-progress");
    clearInterval(state.campaignTimer);
    state.campaignTimer = setInterval(pollCampaign, 1200);
    pollCampaign();
  } catch (error) { toast(error.message); }
  finally { $("runCampaignButton").disabled = false; }
}

async function pollCampaign() {
  if (!state.activeCampaign?.id) return;
  try {
    const campaign = await query(`/api/campaigns/${state.activeCampaign.id}`);
    state.activeCampaign = campaign;
    renderCampaign(campaign);
    if (campaign.activeJobId) {
      const job = await query(`/api/jobs/${campaign.activeJobId}`);
      $("campaignLog").textContent = (job.log || []).join("\n") || "Waiting for variant output.";
      $("campaignLog").scrollTop = $("campaignLog").scrollHeight;
    }
    if (["completed", "failed", "cancelled"].includes(campaign.status)) {
      clearInterval(state.campaignTimer);
      state.campaignTimer = null;
      renderCampaignResults(campaign.variants || []);
      if (campaign.status === "completed") {
        await loadRuns(true);
        showWorkspace("scenario", "scenario-results");
      }
    }
  } catch (error) { toast(error.message); }
}

function renderCampaign(campaign) {
  $("campaignTitle").textContent = campaign.config?.outputPrefix || "Scenario campaign";
  $("campaignSubtitle").textContent = `${campaign.current || 0} of ${campaign.total || 0} variants processed`;
  $("campaignBadge").className = `status-badge ${campaign.status === "completed" ? "ok" : campaign.status === "failed" ? "failed" : "loading"}`;
  $("campaignBadge").innerHTML = `<i></i>${escapeHtml(campaign.status || "queued")}`;
  $("cancelCampaignButton").hidden = !["queued", "running"].includes(campaign.status);
  $("pauseCampaignButton").hidden = campaign.status !== "running";
  $("resumeCampaignButton").hidden = campaign.status !== "paused";
  $("campaignMeterFill").style.width = `${campaign.total ? 100 * (campaign.variants?.length || 0) / campaign.total : 0}%`;
  const completed = campaign.variants?.filter((item) => item.status === "completed").length || 0;
  const failed = campaign.variants?.filter((item) => item.status !== "completed").length || 0;
  const running = campaign.activeJobIds?.length || 0;
  const queued = Math.max(0, campaign.total - (campaign.variants?.length || 0) - running);
  $("campaignMetrics").innerHTML = [["Total", campaign.total], ["Done", completed], ["Running", running], ["Failed", failed], ["Queued", queued], ["Workers", campaign.workers?.length || 1]].map(([label, value]) => `<article class="metric"><span>${label}</span><strong>${value}</strong></article>`).join("");
  $("campaignPhases").innerHTML = (campaign.phases || []).map((phase) => `<div class="campaign-phase ${phase.status}">${escapeHtml(phase.label)}</div>`).join("");
  $("campaignWorkers").innerHTML = `<div class="worker-grid">${(campaign.workers || []).map((worker) => `<div class="worker-card ${worker.status}"><strong>Worker ${worker.id}</strong><span>${escapeHtml(worker.status)}${worker.variant ? ` · variant ${worker.variant}` : ""}</span></div>`).join("")}</div>`;
  const configured = Array.from({ length: campaign.total || 0 }, (_, index) => index + 1);
  const byVariant = new Map((campaign.variants || []).map((variant) => [variant.variant, variant]));
  const activeVariants = new Map((campaign.workers || []).filter((worker) => worker.variant).map((worker) => [worker.variant, worker.status]));
  $("campaignVariants").innerHTML = configured.slice(0, 100).map((variantId, index) => {
    const variant = byVariant.get(variantId);
    const status = campaign.status === "cancelled" && activeVariants.has(variantId)
      ? "cancelled"
      : variant?.status || activeVariants.get(variantId) || "queued";
    return `<div class="variant-item ${status}"><strong>Variant ${variantId}</strong><span>${escapeHtml(status)}${variant?.objective == null ? "" : ` · ${formatNumber(variant.objective, 2)} MEUR`}</span></div>`;
  }).join("");
  $("campaignFailures").textContent = campaign.error || "";
}

async function cancelCampaign() {
  if (!state.activeCampaign?.id) return;
  try {
    state.activeCampaign = await postJson(`/api/campaigns/${state.activeCampaign.id}/cancel`);
    renderCampaign(state.activeCampaign);
    clearInterval(state.campaignTimer);
  } catch (error) { toast(error.message); }
}

async function setCampaignState(action) {
  if (!state.activeCampaign?.id) return;
  try {
    state.activeCampaign = await postJson(`/api/campaigns/${state.activeCampaign.id}/${action}`);
    renderCampaign(state.activeCampaign);
  } catch (error) { toast(error.message); }
}

function renderCampaignResults(variants) {
  const completed = variants.filter((variant) => variant.status === "completed" && variant.objective != null);
  const dimensions = state.activeCampaign?.dimensions || [];
  fillSelect("campaignParameter", dimensions.map((row) => row.key), dimensions[0]?.key, (id) => dimensions.find((row) => row.key === id)?.label || id);
  renderSelectedCampaignParameter(completed);
  loadCampaignSensitivity();
}

async function loadCampaignSensitivity() {
  const campaignId = state.activeCampaign?.id;
  if (!campaignId) return;
  showVisualizationLoading("sensitivityChart", "Estimating sensitivity indices");
  try {
    state.sensitivity = await query(`/api/campaigns/${campaignId}/sensitivity`);
    renderSensitivity();
    renderScenarioDiscovery();
  } catch (error) {
    state.sensitivity = null;
    showVisualizationError("sensitivityChart", error.message);
    $("sensitivityNote").textContent = error.message;
  }
}

function renderSensitivity() {
  const payload = state.sensitivity;
  const indexKey = $("sensitivityIndex").value;
  if (!payload?.available) {
    $("sensitivityNote").textContent = payload?.message || "Run a campaign to estimate sensitivity indices.";
    showEmptyChart("sensitivityChart", payload?.message || "No sensitivity results");
    return;
  }
  const rows = [...payload.indices].sort((a, b) => Math.abs(b[indexKey]) - Math.abs(a[indexKey]));
  $("sensitivityNote").textContent = `${payload.samples} completed variants · ${rows.length} varying parameters · regression-based sensitivity estimators`;
  registerPlotDownload("sensitivityChart", rows, [["label", "Parameter"], ["standardRegression", "Standardised regression"], ["pearson", "Pearson"], ["partialCorrelation", "Partial correlation"], ["standardRankRegression", "Rank regression"], ["partialRankCorrelation", "Partial rank correlation"]], "scenario-sensitivity.csv");
  $("sensitivityChart").className = "chart wide";
  $("sensitivityChart").textContent = "";
  drawPlot("sensitivityChart", [{
    type: "bar", orientation: "h",
    y: rows.map((row) => row.label).reverse(),
    x: rows.map((row) => row[indexKey]).reverse(),
    marker: { color: rows.map((row) => (row[indexKey] >= 0 ? "#286a9b" : "#d75d42")).reverse() },
    hovertemplate: "%{y}<br><b>%{x:.4f}</b><extra></extra>",
  }], { ...plotLayout, margin: { l: 240, r: 24, t: 12, b: 48 }, xaxis: { title: $("sensitivityIndex").selectedOptions[0]?.textContent || "Index", zeroline: true, zerolinecolor: "#9aa8a4", gridcolor: "#e5ebe8" }, yaxis: { automargin: true } }, plotConfig);
}

function renderScenarioDiscovery() {
  const payload = state.sensitivity;
  if (!payload?.available || !payload.discovery.length) {
    $("discoveryScope").textContent = "No box";
    showEmptyChart("discoveryChart", payload?.message || "No scenario discovery results");
    $("discoveryTable").innerHTML = "";
    return;
  }
  const rows = [...payload.discovery].sort((a, b) => a.coverage - b.coverage);
  $("discoveryScope").textContent = `${payload.boxSize} worst variants · objective ≥ ${formatNumber(payload.boxThreshold, 1)} MEUR`;
  registerPlotDownload("discoveryChart", rows, [["label", "Parameter"], ["sampledMin", "Sampled min"], ["sampledMax", "Sampled max"], ["boxMin", "Box min"], ["boxMax", "Box max"], ["coverage", "Share of sampled range"]], "scenario-discovery.csv");
  $("discoveryChart").className = "chart wide";
  $("discoveryChart").textContent = "";
  drawPlot("discoveryChart", [{
    type: "bar", orientation: "h",
    y: rows.map((row) => row.label).reverse(),
    x: rows.map((row) => 100 * row.coverage).reverse(),
    marker: { color: "#087f78" },
    hovertemplate: "%{y}<br>box %{x:.1f}% of the sampled range<extra></extra>",
  }], { ...plotLayout, margin: { l: 240, r: 24, t: 12, b: 48 }, xaxis: { title: "Share of the sampled range covered by the box (%)", range: [0, 100], gridcolor: "#e5ebe8" }, yaxis: { automargin: true } }, plotConfig);
  renderTable("discoveryTable", rows.map((row) => ({ ...row, label: row.label, coveragePercent: 100 * row.coverage })), [
    ["label", "Parameter", "literal"],
    ["boxMin", "Box min"],
    ["boxMax", "Box max"],
    ["sampledMin", "Sampled min"],
    ["sampledMax", "Sampled max"],
    ["coveragePercent", "Range share (%)"],
  ], 3);
}

function renderSelectedCampaignParameter(completed) {
  const parameter = $("campaignParameter").value;
  const downloadRows = completed.map((item) => ({ variant: item.variant, ...item.parameterValues, outputId: item.outputId, status: item.status, objective: item.objective }));
  registerPlotDownload("campaignChart", downloadRows, [["variant", "Variant"], ...parameterIdsForTable(), ["outputId", "Output run"], ["status", "Status"], ["objective", "Objective (MEUR)"]], "scenario-campaign-results.csv");
  $("campaignChart").className = "chart wide";
  $("campaignChart").textContent = "";
  drawPlot("campaignChart", [{
    type: "scatter", mode: "markers", x: completed.map((item) => item.parameterValues?.[parameter]), y: completed.map((item) => item.objective),
    marker: { color: "#ff8617", line: { color: "#5d2f68", width: 1 }, size: 10 },
    text: completed.map((item) => item.outputId), hovertemplate: "%{text}<br>Parameter %{x:.4g}<br><b>%{y:,.2f} MEUR</b><extra></extra>",
  }], { ...plotLayout, xaxis: { title: state.activeCampaign?.dimensions?.find((row) => row.key === parameter)?.label || parameter, gridcolor: "#e5ebe8" }, yaxis: { title: "Objective (MEUR)", gridcolor: "#e5ebe8" } }, plotConfig);
}

function parameterIdsForTable() { return (state.activeCampaign?.dimensions || []).map((row) => [row.key, row.label]); }

async function loadRuns(refresh = false) {
  $("connectionBadge").className = "status-badge loading";
  $("connectionBadge").innerHTML = "<i></i>Scanning runs";
  try {
    const payload = await query("/api/runs", refresh ? { refresh: true } : {});
    state.runs = payload.runs || [];
    $("runCount").textContent = state.runs.length;
    $("connectionBadge").className = "status-badge ok";
    $("connectionBadge").innerHTML = `<i></i>Tulipa UI v${escapeHtml(payload.version || "unknown")}`;
    $("connectionBadge").title = "Connected to the local Tulipa UI server";
    renderRunList();
    if (!state.selectedRun) {
      $("scenarioLabel").textContent = "Saved result index";
      $("runTitle").textContent = "Select a result to load";
      $("runStatus").className = "status-badge neutral";
      $("runStatus").innerHTML = "<i></i>No run loaded";
    }
  } catch (error) {
    $("connectionBadge").className = "status-badge failed";
    $("connectionBadge").innerHTML = "<i></i>API unavailable";
    toast(error.message);
  }
}

function runSummaryLine(run) {
  const years = run.years || [];
  const parts = [];
  if (years.length > 1) parts.push(`${years.length} milestone years · ${years[0]}-${years.at(-1)}`);
  else if (years.length === 1) parts.push(String(years[0]));
  if (run.repDays) parts.push(`${run.repDays} rep days`);
  return parts.join(" · ") || (run.id === run.name ? "Saved output" : run.id);
}

function renderRunList() {
  const term = $("runSearch").value.trim().toLowerCase();
  const runs = state.runs.filter((run) => `${run.name} ${run.id}`.toLowerCase().includes(term));
  $("runList").innerHTML = runs.length ? runs.map((run) => `
    <div class="run-item ${state.selectedRun === run.id ? "active" : ""}">
      <button class="run-open" type="button" data-run="${escapeHtml(run.id)}">
        <strong title="${escapeHtml(run.id)}">${escapeHtml(run.name)}</strong>
        <span class="run-item-meta"><span>${escapeHtml(runSummaryLine(run))}</span><span>${formatDate(run.modifiedAt)}</span></span>
      </button>
      <button class="run-delete" type="button" data-delete-run="${escapeHtml(run.id)}" title="Delete ${escapeHtml(run.name)}" aria-label="Delete ${escapeHtml(run.name)}"><i data-lucide="trash-2"></i></button>
    </div>`).join("") : '<div class="loading-block">No matching result runs</div>';
  renderIcons();
}

function resetSelectedRun() {
  state.resultLoadSequence += 1;
  state.selectedRun = null; state.overview = null; state.metadata = null; state.resultCache.clear();
  $("scenarioLabel").textContent = "Saved result index"; $("runTitle").textContent = "Select a result to load";
  $("runStatus").className = "status-badge neutral"; $("runStatus").innerHTML = "<i></i>No run loaded"; $("runMode").textContent = "-";
  $("resultOverviewLoading").hidden = true;
  renderMetricGrid([["Objective", "-", "MEUR"], ["Solve time", "-", "seconds"], ["Variables", "-", "model size"], ["Representative days", "-", "temporal detail"]]);
  $("resultNotice").hidden = true;
  $("investmentTitle").textContent = "Largest investments";
  ["milestoneCostPanel", "capacityPathwayPanel"].forEach((id) => { $(id).hidden = true; });
  [["costChart", "No run loaded"], ["investmentChart", "No investment results"], ["energyIndicatorChart", "No energy indicators"], ["milestoneCostChart", "No multi-year cost data"], ["capacityPathwayChart", "No capacity pathway data"]].forEach(([id, text]) => { if (window.Plotly) Plotly.purge($(id)); $(id).className = id === "costChart" ? "chart empty" : "chart wide empty"; $(id).textContent = text; });
  $("solverFacts").innerHTML = "<div><dt>Status</dt><dd>-</dd></div>";
}

async function deleteRun(runId) {
  const run = state.runs.find((item) => item.id === runId);
  if (!window.confirm(`Permanently delete ${run?.name || runId}?\n\nThe complete result folder and database will be removed. This cannot be undone.`)) return;
  try {
    const payload = await deleteJson("/api/runs", { run: runId });
    if (state.selectedRun === runId) resetSelectedRun();
    state.runs = payload.runs || []; $("runCount").textContent = state.runs.length; renderRunList();
    toast(`Deleted ${run?.name || runId}`);
  } catch (error) { toast(error.message); }
}

async function selectRun(runId) {
  const loadSequence = ++state.resultLoadSequence;
  state.networkRequestId = (state.networkRequestId || 0) + 1;
  state.selectedRun = runId;
  state.resultCache.clear();
  state.overview = null;
  renderRunList();
  document.querySelectorAll("#panel-results [data-view]").forEach((button) => button.classList.toggle("active", button.dataset.view === "overview"));
  document.querySelectorAll("#panel-results .view").forEach((view) => view.classList.toggle("active", view.id === "view-overview"));
  $("runTitle").textContent = state.runs.find((run) => run.id === runId)?.name || runId.split("/").pop();
  $("scenarioLabel").textContent = "Loading result data";
  $("runStatus").className = "status-badge loading";
  $("runStatus").innerHTML = "<i></i>Loading";
  $("runMode").textContent = "-";
  $("resultOverviewLoading").hidden = false;
  $("flexTechnology").innerHTML = "";
  $("flexSearch").value = "";
  state.flexibilityOptions = [];
  $("balanceActivity").innerHTML = "";
  try {
    const [metadata, overviewPayload] = await Promise.all([
      query("/api/metadata", { run: runId }),
      query("/api/overview", { run: runId }),
    ]);
    if (loadSequence !== state.resultLoadSequence) return;
    applyResultMetadata(metadata);
    state.overview = overviewPayload;
    renderOverview();
    populateControls();
    $("scenarioLabel").textContent = state.overview.summary.scenario || "Tulipa result run";
    const status = String(state.overview.summary.termination_status || "");
    const tone = status === "OPTIMAL" || status === "LOCALLY_SOLVED" ? "ok" : state.overview.hasSolution === false ? "failed" : "neutral";
    $("runStatus").className = `status-badge ${tone}`;
    $("runStatus").innerHTML = `<i></i>${escapeHtml(status || "Saved")}`;
    $("runMode").textContent = state.overview.summary.mode || "result";
  } catch (error) {
    if (loadSequence === state.resultLoadSequence) toast(error.message);
  } finally {
    if (loadSequence === state.resultLoadSequence) $("resultOverviewLoading").hidden = true;
  }
}

function renderMetricGrid(entries) {
  $("metricGrid").innerHTML = entries
    .map(([label, value, note]) => `<article class="metric"><span>${escapeHtml(label)}</span><strong>${escapeHtml(String(value))}</strong><small>${escapeHtml(String(note))}</small></article>`)
    .join("");
}

function showEmptyChart(id, message, wide = true) {
  const host = $(id);
  if (window.Plotly) Plotly.purge(host);
  host.className = wide ? "chart wide empty" : "chart empty";
  host.textContent = message;
}

function renderResultNotice() {
  const { summary, hasSolution, years } = state.overview;
  const notice = $("resultNotice");
  if (hasSolution !== false) { notice.hidden = true; return; }
  const status = String(summary.termination_status || "no status recorded");
  const scope = (years || []).join(", ") || "the requested periods";
  notice.className = "result-notice";
  notice.hidden = false;
  notice.innerHTML = `<strong>No solution was stored for this run (${escapeHtml(status)}).</strong><span>The database holds the model index for ${escapeHtml(scope)}, but every solution value is empty, so costs, investments, dispatch and pathway charts cannot be drawn. Re-run the scenario after resolving the infeasibility to get a multi-year overview.</span>`;
}

function renderMilestoneCosts() {
  const panel = $("milestoneCostPanel");
  panel.hidden = !state.overview.multiYear;
  if (panel.hidden) return;
  const rows = state.overview.milestone?.costs || [];
  if (!rows.some((row) => Math.abs(Number(row.investment) || 0) + Math.abs(Number(row.fixed) || 0) + Math.abs(Number(row.operational) || 0) > 1e-7)) {
    showEmptyChart("milestoneCostChart", "No per-year cost contributions in this result");
    return;
  }
  const years = rows.map((row) => row.year);
  const hasOperational = rows.some((row) => Math.abs(Number(row.operational) || 0) > 1e-7);
  registerPlotDownload("milestoneCostChart", rows, [["year", "Milestone year"], ["investment", "Investment cost (MEUR)"], ["fixed", "Fixed cost (MEUR)"], ["operational", "Operational cost (MEUR)"]], `${state.selectedRun}-milestone-costs.csv`);
  $("milestoneCostChart").className = "chart wide";
  $("milestoneCostChart").textContent = "";
  const traces = [
    { type: "bar", name: "Investment", x: years, y: rows.map((row) => row.investment), marker: { color: "#286a9b" }, hovertemplate: "%{x}: <b>%{y:,.1f} MEUR</b>" },
    { type: "bar", name: "Fixed O&M", x: years, y: rows.map((row) => row.fixed), marker: { color: "#087f78" }, hovertemplate: "%{x}: <b>%{y:,.1f} MEUR</b>" },
  ];
  if (hasOperational) traces.push({ type: "bar", name: "Operational", x: years, y: rows.map((row) => row.operational), marker: { color: "#d99f18" }, hovertemplate: "%{x}: <b>%{y:,.1f} MEUR</b>" });
  drawPlot("milestoneCostChart", traces, { ...plotLayout, barmode: "stack", margin: { l: 88, r: 18, t: 15, b: 58 }, xaxis: { title: "Milestone year", type: "category", gridcolor: "#e5ebe8" }, yaxis: { title: "System cost (MEUR)", gridcolor: "#e5ebe8" }, legend: { orientation: "h", y: -0.18 } }, plotConfig);
}

function renderCapacityPathway() {
  const panel = $("capacityPathwayPanel");
  panel.hidden = !state.overview.multiYear;
  if (panel.hidden) return;
  const rows = state.overview.milestone?.capacity || [];
  if (!rows.length) {
    showEmptyChart("capacityPathwayChart", "No installed capacity results in this run");
    return;
  }
  const years = [...new Set(rows.map((row) => Number(row.year)))].sort((a, b) => a - b);
  const byAsset = new Map();
  rows.forEach((row) => {
    if (!byAsset.has(row.asset)) byAsset.set(row.asset, new Map());
    byAsset.get(row.asset).set(Number(row.year), Number(row.units) || 0);
  });
  registerPlotDownload("capacityPathwayChart", rows.map((row) => ({ ...row, unit: state.technologyUnits.get(row.asset) || "units" })), [["asset", "Asset"], ["year", "Milestone year"], ["units", "Installed capacity"], ["unit", "Unit"]], `${state.selectedRun}-capacity-pathway.csv`);
  $("capacityPathwayChart").className = "chart wide";
  $("capacityPathwayChart").textContent = "";
  const traces = [...byAsset.entries()].map(([asset, values], index) => ({
    type: "scatter", mode: "lines+markers", name: cleanName(asset),
    x: years, y: years.map((year) => values.get(year) ?? null),
    line: { color: technologyCostPalette[index % technologyCostPalette.length], width: 2.2 },
    marker: { size: 7 },
    customdata: years.map(() => state.technologyUnits.get(asset) || "units"),
    hovertemplate: "%{x}: <b>%{y:,.3f} %{customdata}</b>",
  }));
  drawPlot("capacityPathwayChart", traces, { ...plotLayout, margin: { l: 88, r: 300, t: 15, b: 58 }, xaxis: { title: "Milestone year", type: "category", gridcolor: "#e5ebe8" }, yaxis: { title: "Installed capacity (asset-specific units)", rangemode: "tozero", gridcolor: "#e5ebe8" }, legend: { orientation: "v", x: 1.02, xanchor: "left", y: 1, yanchor: "top", font: { size: 10 }, itemsizing: "constant" } }, plotConfig);
}

function renderInvestments(investments) {
  const multiYear = Boolean(state.overview.multiYear);
  $("investmentTitle").textContent = multiYear ? "Investments by milestone year" : "Largest investments";
  const pathway = (state.overview.milestone?.investments || []).filter((row) => Number(row.units) > 1e-7);
  if (multiYear && pathway.length) {
    const years = [...new Set(pathway.map((row) => Number(row.year)))].sort((a, b) => a - b);
    const assets = [...new Set(pathway.map((row) => row.asset))].reverse();
    const lookup = new Map(pathway.map((row) => [`${row.asset}|${Number(row.year)}`, row]));
    registerPlotDownload("investmentChart", pathway.map((row) => ({ ...row, unit: state.technologyUnits.get(row.asset) || "units" })), [["asset", "Asset"], ["year", "Milestone year"], ["units", "Invested capacity"], ["unit", "Unit"], ["cost", "Investment cost (MEUR)"]], `${state.selectedRun}-investments.csv`);
    $("investmentChart").className = "chart wide";
    $("investmentChart").textContent = "";
    drawPlot("investmentChart", years.map((year, index) => ({
      type: "bar", orientation: "h", name: String(year),
      y: assets.map((asset) => cleanName(asset)),
      x: assets.map((asset) => Number(lookup.get(`${asset}|${year}`)?.units) || 0),
      marker: { color: palette[index % palette.length] },
      customdata: assets.map((asset) => [Number(lookup.get(`${asset}|${year}`)?.cost) || 0, state.technologyUnits.get(asset) || "units"]),
      hovertemplate: "%{y}<br><b>%{x:,.3f} %{customdata[1]}</b><br>%{customdata[0]:,.2f} MEUR",
    })), { ...plotLayout, barmode: "group", margin: { l: 230, r: 18, t: 14, b: 48 }, xaxis: { title: "Invested capacity (asset-specific units)", gridcolor: "#e5ebe8" }, yaxis: { automargin: true }, legend: { orientation: "h", y: -0.16, title: { text: "Milestone year" } } }, plotConfig);
    return;
  }
  const top = investments.filter((row) => Number(row.units_invested) > 1e-7).slice(0, 24).reverse();
  if (!top.length) {
    showEmptyChart("investmentChart", state.overview.hasSolution === false ? "No investment results — this run has no solution" : "No investments above the reporting threshold");
    return;
  }
  const investmentRows = top.map((row) => ({ ...row, unit: state.technologyUnits.get(row.asset) || "units" }));
  registerPlotDownload("investmentChart", investmentRows, [["asset", "Asset"], ["milestone_year", "Year"], ["units_invested", "Invested capacity"], ["unit", "Unit"], ["investment_cost", "Investment cost (MEUR)"]], `${state.selectedRun}-investments.csv`);
  $("investmentChart").className = "chart wide";
  $("investmentChart").textContent = "";
  drawPlot("investmentChart", [{
    type: "bar", orientation: "h", y: top.map((row) => cleanName(row.asset)), x: top.map((row) => row.units_invested),
    marker: { color: top.map((row) => regionColor(row.asset)) },
    customdata: top.map((row) => [row.investment_cost, state.technologyUnits.get(row.asset) || "units"]),
    hovertemplate: "%{y}<br><b>%{x:,.3f} %{customdata[1]}</b><br>%{customdata[0]:,.2f} MEUR<extra></extra>",
  }], { ...plotLayout, margin: { l: 220, r: 18, t: 14, b: 48 }, xaxis: { title: "Invested capacity (asset-specific units)", gridcolor: "#e5ebe8" }, yaxis: { automargin: true } }, plotConfig);
}

function renderOverview() {
  const { summary, timing, costs, investments, solverSettings, years } = state.overview;
  const metrics = [
    ["Objective", formatNumber(summary.objective, 2), "MEUR"],
    ["Solve time", formatNumber(timing.solve_sec, 1), "seconds"],
    ["Variables", formatNumber(summary.model_variables, 0), "model size"],
    ["Representative days", formatNumber(summary.n_repDays, 0), "temporal detail"],
  ];
  if (state.overview.multiYear) metrics.push(["Milestone years", String((years || []).length), (years || []).join(" · ")]);
  renderMetricGrid(metrics);
  renderResultNotice();

  const filteredCosts = costs.filter((row) => Number.isFinite(Number(row.value)) && Math.abs(Number(row.value)) > 1e-7);
  if (!filteredCosts.length) {
    showEmptyChart("costChart", state.overview.hasSolution === false ? "No cost breakdown — this run has no solution" : "No non-zero cost components", false);
  } else {
    $("costChart").className = "chart";
    $("costChart").textContent = "";
    registerPlotDownload("costChart", filteredCosts, [["name", "Cost component"], ["value", "Value (MEUR)"]], `${state.selectedRun}-costs.csv`);
    drawPlot("costChart", [{
      type: "bar", orientation: "h",
      y: filteredCosts.map((row) => cleanName(row.name)).reverse(),
      x: filteredCosts.map((row) => row.value).reverse(),
      marker: { color: filteredCosts.map((_, index) => palette[index % palette.length]).reverse() },
      hovertemplate: "%{y}<br><b>%{x:,.2f} MEUR</b><extra></extra>",
    }], { ...plotLayout, margin: { l: 190, r: 18, t: 14, b: 48 }, xaxis: { title: "MEUR", gridcolor: "#e5ebe8" }, yaxis: { automargin: true } }, plotConfig);
  }

  const facts = [
    ["Termination", summary.termination_status], ["Primal status", summary.primal_status],
    ["Milestone years", (years || []).join(", ")],
    ["Total time", `${formatNumber(timing.total_sec, 1)} s`], ["Threads", summary.threads],
    ["Clustering", summary.clustering_method], ["Crossover", setting(solverSettings, "Crossover")],
    ["Barrier method", setting(solverSettings, "Method")], ["Constraints", formatNumber(summary.model_structural_constraints, 0)],
  ].filter(([, value]) => value != null && value !== "-" && value !== "");
  $("solverFacts").innerHTML = facts.map(([name, value]) => `<div><dt>${escapeHtml(name)}</dt><dd>${escapeHtml(value)}</dd></div>`).join("");

  renderMilestoneCosts();
  renderInvestments(investments);
  renderCapacityPathway();

  const indicatorRows = state.overview.energyIndicators?.rows || [];
  const indicatorHost = $("energyIndicatorChart");
  if (!indicatorRows.length) {
    indicatorHost.className = "chart wide empty";
    indicatorHost.textContent = "No energy indicators available";
  } else {
    registerPlotDownload("energyIndicatorChart", indicatorRows, [["year", "Year"], ["primaryEnergy", "Primary energy (PJ/year)"], ["finalEnergy", "Final energy (PJ/year)"], ["electricFinalEnergy", "Electric final energy (PJ/year)"], ["electrificationRate", "Electrification rate (%)"], ["netElectricityImports", "Net electricity imports (PJ/year)"]], `${state.selectedRun}-energy-indicators.csv`);
    indicatorHost.className = "chart wide";
    indicatorHost.textContent = "";
    const years = indicatorRows.map((row) => row.year);
    drawPlot("energyIndicatorChart", [
      { type: "bar", name: "Primary energy", x: years, y: indicatorRows.map((row) => row.primaryEnergy), marker: { color: "#286a9b" }, hovertemplate: "Primary energy<br>%{x}: <b>%{y:,.2f} PJ/year</b><extra></extra>" },
      { type: "bar", name: "Final energy", x: years, y: indicatorRows.map((row) => row.finalEnergy), marker: { color: "#087f78" }, hovertemplate: "Final energy<br>%{x}: <b>%{y:,.2f} PJ/year</b><extra></extra>" },
      { type: "scatter", mode: "lines+markers", name: "Electrification", x: years, y: indicatorRows.map((row) => row.electrificationRate), yaxis: "y2", line: { color: "#d75d42", width: 2.5 }, marker: { size: 8 }, hovertemplate: "Electrification<br>%{x}: <b>%{y:,.2f}%</b><extra></extra>" },
    ], { ...plotLayout, barmode: "group", margin: { l: 78, r: 92, t: 15, b: 58 }, xaxis: { title: "Milestone year", type: "category", gridcolor: "#e5ebe8" }, yaxis: { title: "Energy (PJ/year)", gridcolor: "#e5ebe8" }, yaxis2: { title: "Electrification (%)", overlaying: "y", side: "right", rangemode: "tozero", showgrid: false }, legend: { orientation: "h", y: -0.18 } }, plotConfig);
  }
  const definitions = state.overview.energyIndicators?.definitions || {};
  $("energyIndicatorMethod").title = [definitions.primaryEnergy, definitions.finalEnergy, definitions.electrificationRate].filter(Boolean).join(" ");
}

function populateControls() {
  const { hubs, years, repPeriods } = state.overview;
  const preferredHub = hubs.find((hub) => /Electricity_HV_Post$/.test(hub)) || hubs.find((hub) => /Electricity/.test(hub)) || hubs[0];
  fillSelect("hubSelect", hubs, preferredHub, cleanName);
  fillSelect("dispatchYear", years, years.at(-1));
  fillSelect("networkYear", years, years.at(-1));
  fillSelect("flexYear", years, years.at(-1));
  fillSelect("emissionsYear", years, years.at(-1));
  fillSelect("repPeriod", repPeriods, repPeriods[0], (value) => `Period ${value}`);
  const single = (years || []).length < 2;
  $("flexYear").disabled = single;
  $("emissionsYear").disabled = single;
}

async function loadFlexibilityOptions() {
  if (!state.selectedRun) return;
  const payload = await resultQuery("/api/flexibility/options", { run: state.selectedRun });
  state.flexibilityOptions = payload.technologies || [];
  $("flexSearch").value = "";
  $("flexNode").innerHTML = (payload.nodes || []).map((item) => `<option value="${escapeHtml(item.id)}" ${item.id === "__all__" ? "selected" : ""}>${escapeHtml(item.name || item.id)}</option>`).join("");
  renderFlexibilityOptions("__total_power_load__");
}

/** Rebuild the grouped technology list under the search filter, returning the resulting selection. */
function renderFlexibilityOptions(preferred) {
  const select = $("flexTechnology"), all = state.flexibilityOptions || [];
  const term = $("flexSearch").value.trim().toLowerCase();
  const matches = term ? all.filter((item) => [item.name, item.technology, item.family].some((field) => String(field ?? "").toLowerCase().includes(term))) : all;
  const wanted = preferred ?? select.value;
  const families = Map.groupBy(matches, (item) => item.family);
  select.innerHTML = matches.length
    ? [...families.entries()].map(([family, items]) => `<optgroup label="${escapeHtml(family)}">${items.map((item) => `<option value="${escapeHtml(item.technology)}" data-family="${escapeHtml(item.family)}">${escapeHtml(item.name && item.name !== item.technology ? item.name : cleanName(item.technology))}</option>`).join("")}</optgroup>`).join("")
    : `<option value="">${all.length ? "No technology matches this search" : "No flexibility contracts in this run"}</option>`;
  select.value = matches.some((item) => item.technology === wanted) ? wanted : matches[0]?.technology || "";
  $("flexFamily").textContent = select.selectedOptions[0]?.dataset.family || (all.length ? "Flexibility" : "No flexibility data");
  updateFlexibilityControls();
  return select.value;
}

function updateFlexibilityControls() {
  $("flexNode").disabled = $("flexTechnology").value !== "__total_power_load__";
}

function flexibilitySeriesStyle(series, index) {
  const normalized = String(series).toLowerCase();
  if (/reference|without flexibility|baseline/.test(normalized)) return { name: "Reference", width: 2.4, color: "#17252b", dash: "solid" };
  if (/flexible operation|with flexibility/.test(normalized)) return { name: "Flexible Operation", width: 2.4, color: "#e3ad2f", dash: "dash" };
  if (normalized === "charging") return { name: "Charging", width: 2.4, color: "#3f7fa6", dash: "solid" };
  if (normalized === "discharging") return { name: "Discharging", width: 2.4, color: "#e3ad2f", dash: "solid" };
  if (normalized === "state of charge") return { name: "State of charge", width: 1.8, color: "#2f7d55", dash: "dot" };
  return { name: series, width: 2.4, color: palette[index % palette.length], dash: "solid" };
}

function robustPriceRange(rows, coverage = .95) {
  const values = rows.map((row) => Number(row.value)).filter(Number.isFinite).sort((left, right) => left - right);
  if (!values.length) return null;
  const quantile = values[Math.max(0, Math.ceil(values.length * coverage) - 1)];
  const candidate = Math.max(1, Math.min(values.at(-1), Math.max(0, quantile) * 1.05));
  const magnitude = 10 ** Math.floor(Math.log10(candidate));
  const fraction = candidate / magnitude;
  const rounded = (fraction <= 1 ? 1 : fraction <= 2 ? 2 : fraction <= 5 ? 5 : 10) * magnitude;
  const minimum = Math.min(0, values[0]);
  return [minimum, Math.max(minimum + 1, rounded)];
}

async function loadFlexibility() {
  if (!state.selectedRun || !$("flexTechnology").value) return;
  showVisualizationLoading("flexChart", "Loading flexibility response");
  try {
    const windowDays = Number($("flexWindowDays").value) || 7;
    const payload = await resultQuery("/api/flexibility", {
      run: state.selectedRun, technology: $("flexTechnology").value,
      node: $("flexNode").value, year: $("flexYear").value, startHour: 1, hours: 1_000_000,
    });
    const groups = Map.groupBy(payload.rows || [], (row) => row.series);
    const traces = [...groups.entries()].map(([series, rows], index) => {
      const style = flexibilitySeriesStyle(series, index);
      return {
        type: "scatter", mode: "lines", name: style.name,
        x: [...rows.map((row) => row.hour), rows.at(-1).hour + 1], y: [...rows.map((row) => row.value), rows.at(-1).value],
        line: { width: style.width, color: style.color, dash: style.dash, shape: "hv" },
        hovertemplate: `${escapeHtml(style.name)}<br>Hour %{x:.0f}<br><b>%{y:,.4f} ${escapeHtml(payload.flowUnit || "units/h")}</b><extra></extra>`,
      };
    });
    if (payload.prices?.length) traces.push({
      type: "scatter", mode: "lines", name: payload.priceLabel || "Commodity price", yaxis: "y2",
      x: payload.prices.map((row) => row.hour), y: payload.prices.map((row) => row.value),
      line: { width: 1.4, color: "#c74435", dash: "dot", shape: "hv" },
      hovertemplate: `${escapeHtml(payload.priceLabel || "Commodity price")}<br>Hour %{x:.0f}<br><b>%{y:,.3f} ${escapeHtml(payload.priceUnit || "MEUR/unit")}</b><extra></extra>`,
    });
    const downloadRows = [...(payload.rows || []).map((row) => ({ ...row, unit: payload.flowUnit })), ...(payload.prices || []).map((row) => ({ ...row, unit: payload.priceUnit }))];
    registerPlotDownload("flexChart", downloadRows, [["hour", "Hour of year"], ["series", "Series"], ["value", "Value"], ["unit", "Unit"]], `${state.selectedRun}-flexibility-${$("flexTechnology").value}.csv`);
    $("flexChart").className = "chart dispatch-chart";
    $("flexChart").textContent = "";
    $("flexTitle").textContent = payload.name && payload.name !== payload.technology ? payload.name : cleanName(payload.technology);
    $("flexFamily").textContent = payload.family || "Flexibility";
    $("flexUnit").textContent = payload.prices?.length ? `${payload.flowUnit} · ${payload.priceUnit}` : payload.flowUnit || "hourly flow";
    const visibleEnd = Math.min(payload.maxHour, 1 + windowDays * 24);
    const compactPlot = window.innerWidth < 700;
    const priceRange = robustPriceRange(payload.prices || []);
    $("flexChart").dataset.priceAxisMaximum = priceRange ? String(priceRange[1]) : "";
    drawPlot("flexChart", traces, {
      ...plotLayout, margin: { l: 78, r: compactPlot ? 112 : 170, t: 58, b: 105 }, hovermode: "x unified", legend: { orientation: "h", x: 0, y: 1.12, xanchor: "left", yanchor: "bottom" },
      xaxis: { title: `Hour of ${payload.year}`, range: [1, visibleEnd], gridcolor: "#e5ebe8", rangeslider: { visible: true, range: [1, payload.maxHour], thickness: .14, bgcolor: "#ffffff", bordercolor: "#d8dfdc", borderwidth: 1 } },
      yaxis: { title: `Operation (${payload.flowUnit || "units/h"})`, gridcolor: "#e5ebe8" },
      ...(payload.prices?.length ? { yaxis2: { title: { text: `${payload.priceLabel || "Commodity price"} (${payload.priceUnit || "MEUR/unit"})`, standoff: compactPlot ? 14 : 24 }, overlaying: "y", side: "right", range: priceRange, showgrid: false, automargin: true, ticks: "outside", ticklen: 4 } } : {}),
    }, plotConfig);
  } catch (error) { showVisualizationError("flexChart", "Flexibility response could not be loaded"); toast(error.message); }
}

async function loadDispatch() {
  if (!state.selectedRun || !$("hubSelect").value) return;
  showVisualizationLoading("dispatchChart", "Loading dispatch");
  try {
    const payload = await resultQuery("/api/dispatch", { run: state.selectedRun, hub: $("hubSelect").value, year: $("dispatchYear").value, repPeriod: $("repPeriod").value });
    const unit = hourlyUnit(payload.hub);
    registerPlotDownload("dispatchChart", payload.rows || [], [["timestep", "Time block"], ["rep_period", "Representative period"], ["series", "Asset"], ["direction", "Side"], ["value", `Flow (${unit})`]], `${state.selectedRun}-dispatch-${payload.hub}.csv`);
    const groups = Map.groupBy(payload.rows, (row) => row.series);
    const traces = [...groups.entries()].map(([series, rows], index) => ({
      type: "scatter", mode: "lines", stackgroup: rows[0].direction, name: cleanName(series),
      x: rows.map((row) => row.timestep), y: rows.map((row) => row.value),
      line: { width: 1.5, color: palette[index % palette.length] },
      hovertemplate: `${escapeHtml(cleanName(series))}<br>Block %{x}<br><b>%{y:,.3f} ${escapeHtml(unit)}</b><extra></extra>`,
    }));
    $("dispatchChart").className = "chart dispatch-chart";
    $("dispatchChart").textContent = "";
    $("dispatchTitle").textContent = cleanName(payload.hub);
    $("dispatchUnit").textContent = unit;
    drawPlot("dispatchChart", traces, { ...plotLayout, hovermode: "x unified", legend: { orientation: "h", y: -0.2 }, xaxis: { title: "Time block", gridcolor: "#e5ebe8" }, yaxis: { title: `Supply (+) / demand (-) (${unit})`, zerolinecolor: "#17252b", gridcolor: "#e5ebe8" } }, plotConfig);
  } catch (error) { showVisualizationError("dispatchChart", "Dispatch could not be loaded"); toast(error.message); }
}

async function loadNetwork() {
  if (!state.selectedRun) return;
  updateNetwork3dControls();
  const requestId = (state.networkRequestId || 0) + 1;
  state.networkRequestId = requestId;
  if (state.network3dCleanup) { state.network3dCleanup(); state.network3dCleanup = null; }
  if (!state.networkInteractive) showVisualizationLoading("networkMap", "Loading regional network");
  try {
    const payload = await resultQuery("/api/network", { run: state.selectedRun, year: $("networkYear").value, commodity: $("commoditySelect").value });
    const geography = await loadClusterGeography([
      ...(payload.links || []).flatMap((link) => [link.source, link.target]),
      ...(payload.nodeDemand || []).map((row) => row.id),
      ...(payload.nodeVres || []).map((row) => row.id),
    ]);
    if (requestId !== state.networkRequestId) return;
    if ($("networkDimension").value === "3d") {
      state.networkInteractive?.destroy(); state.networkInteractive = null;
      renderNetworkMap3D(payload.links || [], geography, payload.externalNodes || [], payload.nodeDemand || [], payload.nodeVres || [], payload.nodeVresCapacity || [], payload.nodeVresPotential || []);
    } else renderInteractiveNetworkMap(payload, geography);
    renderTable("networkTable", (payload.links || []).slice(0, 50), [["source", "From"], ["target", "To"], ["commodity", "Carrier"], ["value", "Net flow"], ["unit", "Unit"]]);
    const units = [...new Set((payload.links || []).map((link) => link.unit))].join(" / ");
    const barMode = $("network3dBars").value;
    const metricRows = barMode === "demand" ? payload.nodeDemand || [] : barMode === "potential" ? payload.nodeVresPotential || [] : barMode === "capacity" ? payload.nodeVresCapacity || [] : payload.nodeVres || [];
    const metricNodes = new Set(metricRows.map((row) => row.id)).size;
    const activeCorridors = (payload.links || []).filter(link => Number(link.value) > 1e-9).length;
    $("networkSummary").textContent = payload.available ? ($("networkDimension").value === "3d" ? `${activeCorridors} active corridors · ${metricNodes} ${barMode === "demand" ? "demand" : "VRES"} nodes` : `${activeCorridors} active corridors · ${units}`) : "No regional links";
  } catch (error) {
    if (requestId !== state.networkRequestId) return;
    if (!state.networkInteractive) showVisualizationError("networkMap", "Regional network could not be loaded");
    toast(error.message);
  }
}

// Deepest zoom each free tile service publishes.
const MAX_TILE_ZOOM = { dark: 16, light: 16, osm: 19, satellite: 19 };

// Carto's light_all now answers every request with an "API KEY REQUIRED" watermark, so the light
// basemap uses Esri's key-free canvas service instead.
function mapTileUrl(mapMode, zoom, x, y) {
  if (mapMode === "dark") return `https://server.arcgisonline.com/ArcGIS/rest/services/Canvas/World_Dark_Gray_Base/MapServer/tile/${zoom}/${y}/${x}`;
  if (mapMode === "light") return `https://server.arcgisonline.com/ArcGIS/rest/services/Canvas/World_Light_Gray_Base/MapServer/tile/${zoom}/${y}/${x}`;
  if (mapMode === "osm") return `https://tile.openstreetmap.org/${zoom}/${x}/${y}.png`;
  if (mapMode === "satellite") return `https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/${zoom}/${y}/${x}`;
  return "";
}

function mapTileDescriptors(mapMode, bounds, zoom = 6) {
  if (!["dark", "light", "osm", "satellite"].includes(mapMode)) return [];
  const tileCount = 2 ** zoom;
  const longitudeToTile = (longitude) => (longitude + 180) / 360 * tileCount;
  const latitudeToTile = (latitude) => (1 - Math.asinh(Math.tan(latitude * Math.PI / 180)) / Math.PI) / 2 * tileCount;
  const tileToLongitude = (tile) => tile / tileCount * 360 - 180;
  const tileToLatitude = (tile) => Math.atan(Math.sinh(Math.PI * (1 - 2 * tile / tileCount))) * 180 / Math.PI;
  const xStart = Math.floor(longitudeToTile(bounds.minX)), xEnd = Math.floor(longitudeToTile(bounds.maxX));
  const yStart = Math.floor(latitudeToTile(bounds.maxY)), yEnd = Math.floor(latitudeToTile(bounds.minY));
  const tiles = [];
  for (let x = xStart; x <= xEnd; x += 1) for (let y = yStart; y <= yEnd; y += 1) {
    tiles.push({ url: mapTileUrl(mapMode, zoom, x, y), northwest: [tileToLongitude(x), tileToLatitude(y)], southeast: [tileToLongitude(x + 1), tileToLatitude(y + 1)] });
  }
  return tiles;
}

function mapTileLayer(mapMode, bounds, project, zoom = 6) {
  return mapTileDescriptors(mapMode, bounds, zoom).map((tile) => {
    const northwest = project(tile.northwest), southeast = project(tile.southeast);
    return `<image class="map-tile" href="${tile.url}" x="${northwest[0]}" y="${northwest[1]}" width="${southeast[0] - northwest[0]}" height="${southeast[1] - northwest[1]}" preserveAspectRatio="none"></image>`;
  }).join("");
}

const EUROPE_MAP_BOUNDS = { minX: -25, maxX: 45, minY: 32, maxY: 72 };
const NETHERLANDS_MAP_BOUNDS = { minX: 3.2, maxX: 7.3, minY: 50.7, maxY: 53.7 };

function fitNetworkView(points, baseWidth, baseHeight) {
  if (!points.length) return { x: 0, y: 0, width: baseWidth, height: baseHeight };
  const xs = points.map((point) => point[0]), ys = points.map((point) => point[1]);
  const rangeX = Math.max(1, Math.max(...xs) - Math.min(...xs)), rangeY = Math.max(1, Math.max(...ys) - Math.min(...ys));
  let width = Math.max(baseWidth / 20, rangeX * 1.12), height = Math.max(baseHeight / 20, rangeY * 1.12);
  const aspect = baseWidth / baseHeight;
  if (width / height < aspect) width = height * aspect; else height = width / aspect;
  width = Math.min(baseWidth, width); height = Math.min(baseHeight, height);
  const centerX = (Math.min(...xs) + Math.max(...xs)) / 2, centerY = (Math.min(...ys) + Math.max(...ys)) / 2;
  return { x: Math.max(0, Math.min(baseWidth - width, centerX - width / 2)), y: Math.max(0, Math.min(baseHeight - height, centerY - height / 2)), width, height };
}

function geographicBounds(points, fallback = EUROPE_MAP_BOUNDS) {
  if (!points.length) return fallback;
  const xs = points.map((point) => point[0]), ys = points.map((point) => point[1]);
  const longitudeMargin = Math.max(.6, (Math.max(...xs) - Math.min(...xs)) * .18), latitudeMargin = Math.max(.45, (Math.max(...ys) - Math.min(...ys)) * .18);
  return { minX: Math.max(fallback.minX, Math.min(...xs) - longitudeMargin), maxX: Math.min(fallback.maxX, Math.max(...xs) + longitudeMargin), minY: Math.max(fallback.minY, Math.min(...ys) - latitudeMargin), maxY: Math.min(fallback.maxY, Math.max(...ys) + latitudeMargin) };
}

function renderNetworkMap(links, geography, externalNodes = [], nodeDemand = [], mapMode = "conceptual") {
  const element = $("networkMap");
  element.className = `network-map ${mapMode} ${state.networkPaused ? "regional-flow-paused" : ""}`;
  const width = 1600, height = 1100, padding = 24, bounds = EUROPE_MAP_BOUNDS;
  const mercatorX = (longitude) => longitude * Math.PI / 180;
  const mercatorY = (latitude) => Math.asinh(Math.tan(latitude * Math.PI / 180));
  const minMercatorX = mercatorX(bounds.minX), maxMercatorX = mercatorX(bounds.maxX), minMercatorY = mercatorY(bounds.minY), maxMercatorY = mercatorY(bounds.maxY);
  const scale = Math.min((width - 2 * padding) / (maxMercatorX - minMercatorX), (height - 2 * padding) / (maxMercatorY - minMercatorY));
  const offsetX = (width - (maxMercatorX - minMercatorX) * scale) / 2;
  const offsetY = (height - (maxMercatorY - minMercatorY) * scale) / 2;
  const project = ([x, y]) => [offsetX + (mercatorX(x) - minMercatorX) * scale, height - offsetY - (mercatorY(y) - minMercatorY) * scale];
  const unproject = ([x, y]) => [
    ((x - offsetX) / scale + minMercatorX) * 180 / Math.PI,
    Math.atan(Math.sinh((height - offsetY - y) / scale + minMercatorY)) * 180 / Math.PI,
  ];
  const mapX = project([bounds.minX, bounds.maxY])[0], mapY = project([bounds.minX, bounds.maxY])[1];
  const mapWidth = (maxMercatorX - minMercatorX) * scale, mapHeight = (maxMercatorY - minMercatorY) * scale;
  // A national run carries no CL regions, so only the clusters the run actually
  // uses get a marker; otherwise the geojson would paint 30 phantom nodes on it.
  const activeIds = new Set([...links.flatMap((link) => [link.source, link.target]), ...nodeDemand.map((row) => row.id)]);
  const activeExternalNodes = externalNodes.filter((node) => activeIds.has(node.id));
  const coordinateById = new Map(activeExternalNodes.map((node) => [node.id, [Number(node.longitude), Number(node.latitude)]]));
  const clusterPoints = new Map();
  const clusterNames = new Map();
  geography.features.forEach((feature) => {
    const id = `CL${feature.properties.cluster_id}`;
    if (!clusterPoints.has(id)) clusterPoints.set(id, []);
    clusterPoints.get(id).push(...flattenCoordinates(feature.geometry.coordinates));
    if (feature.properties.cluster_type === "Fixed_IC") clusterNames.set(id, feature.properties.statnaam);
  });
  const centroids = new Map();
  clusterPoints.forEach((clusterCoordinates, id) => {
    const center = clusterCoordinates.reduce((sum, point) => [sum[0] + point[0], sum[1] + point[1]], [0, 0]).map((value) => value / clusterCoordinates.length);
    coordinateById.set(id, center);
    centroids.set(id, project(center));
  });
  activeExternalNodes.forEach((node) => centroids.set(node.id, project(coordinateById.get(node.id))));
  const activeProjectedPoints = [...activeIds].map((id) => centroids.get(id)).filter(Boolean);
  const landProjectedPoints = [...centroids].filter(([id]) => id.startsWith("CL")).map(([, point]) => point);
  const initialView = fitNetworkView(landProjectedPoints.length ? landProjectedPoints : activeProjectedPoints, width, height);
  const initialPixelScale = initialView.width / 900;
  const paths = !$("networkMunicipalities").checked ? "" : geography.features.map((feature, index) => {
    const id = `CL${feature.properties.cluster_id}`;
    const rings = feature.geometry.type === "Polygon" ? feature.geometry.coordinates : feature.geometry.coordinates.flat();
    const data = rings.map((ring) => ring.map((point, index) => `${index ? "L" : "M"}${project(point).join(",")}`).join(" ") + " Z").join(" ");
    const municipality = feature.properties.statnaam || id;
    const clusterName = clusterNames.get(id) || id;
    return `<path class="map-region" data-feature-index="${index}" d="${data}"><title>${escapeHtml(municipality)} · ${escapeHtml(clusterName)}</title></path>`;
  }).join("");
  // Corridor thickness follows installed transfer capacity (falls back to flow if a dataset has no capacity data).
  const capacityMagnitudes = links.map((link) => Math.max(0, Number(link.capacity) || 0)).filter((value) => value > 0);
  const hasCapacityData = capacityMagnitudes.length > 0;
  const flowMagnitudes = links.map((link) => Math.max(0, Number(link.value))).filter((value) => value > 0);
  const maximumFlow = Math.max(1, ...flowMagnitudes, 1);
  const FLOW_VISIBILITY_RATIO = 1e-4;
  const thicknessMagnitudes = hasCapacityData ? capacityMagnitudes : flowMagnitudes;
  const minimumRoot = Math.sqrt(thicknessMagnitudes.length ? Math.min(...thicknessMagnitudes) : 1), maximumRoot = Math.sqrt(thicknessMagnitudes.length ? Math.max(...thicknessMagnitudes) : 1);
  const corridorWidth = (link) => (minimumRoot === maximumRoot ? 4 : 1 + (Math.sqrt(Math.max(0, Number(hasCapacityData ? link.capacity : link.value))) - minimumRoot) / (maximumRoot - minimumRoot) * 6) * initialPixelScale;
  const flowPaths = links.map((link, index) => {
    const source = centroids.get(link.source), target = centroids.get(link.target);
    if (!source || !target) return "";
    const color = carrierColor(link.commodity), widthValue = corridorWidth(link);
    const flowValue = Math.max(0, Number(link.value) || 0), flowRatio = Math.sqrt(flowValue / maximumFlow);
    const hasFlow = flowValue > maximumFlow * FLOW_VISIBILITY_RATIO;
    const pulseWidth = Math.max(.3 * initialPixelScale, (.2 + flowRatio * .55) * widthValue);
    const title = `${link.source} → ${link.target} · ${link.commodity}: ${formatNumber(link.value, 2)} ${link.unit}`;
    const dx = target[0] - source[0], dy = target[1] - source[1], length = Math.max(1, Math.hypot(dx, dy));
    const midpoint = [(source[0] + target[0]) / 2, (source[1] + target[1]) / 2];
    const flowPath = `M${source[0]},${source[1]} L${midpoint[0]},${midpoint[1]} L${target[0]},${target[1]}`;
    const offsetX = -dy / length * 5 * initialPixelScale, offsetY = dx / length * 5 * initialPixelScale;
    const hitPoints = [[source[0] + offsetX, source[1] + offsetY], [target[0] + offsetX, target[1] + offsetY], [target[0] - offsetX, target[1] - offsetY], [source[0] - offsetX, source[1] - offsetY]].map((point) => point.join(",")).join(" ");
    // A near-zero flow gets no animated indicator; only corridors actually carrying flow do.
    const pulse = hasFlow ? `<path class="regional-flow-pulse" d="${flowPath}" pathLength="100" stroke="${color}" stroke-width="${pulseWidth}" data-base-width="${pulseWidth}"></path>` : "";
    return `<g class="regional-flow-group" data-flow-index="${index}"><polygon class="map-flow-hit" points="${hitPoints}"><title>${title}</title></polygon><path class="map-flow regional-flow-base" d="${flowPath}" stroke="${color}" stroke-width="${widthValue}" data-base-width="${widthValue}" marker-mid="url(#arrow-${carrierKey(link.commodity)})"><title>${title}</title></path>${pulse}</g>`;
  }).join("");
  const internalNodes = [...clusterPoints.keys()].filter((id) => activeIds.has(id)).map((id) => [id, centroids.get(id)]);
  const labelPlacements = fanOutMapLabels(internalNodes.map(([, point]) => point), initialPixelScale);
  const nodes = internalNodes.map(([id, point], nodeIndex) => {
    const radius = 3.2 * initialPixelScale, fontSize = 10 * initialPixelScale;
    const { dx, dy, anchor } = labelPlacements[nodeIndex];
    return `<g class="map-node-group" data-cluster-id="${id}"><title>${escapeHtml(clusterNames.get(id) || id)} · ${id}</title><circle class="map-node" cx="${point[0]}" cy="${point[1]}" r="${radius}" data-base-r="${radius}"></circle><text class="map-label ${clusterNames.has(id) ? "industrial" : ""}" x="${point[0] + dx}" y="${point[1] + dy}" text-anchor="${anchor}" font-size="${fontSize}" data-point-x="${point[0]}" data-point-y="${point[1]}" data-base-dx="${dx}" data-base-dy="${dy}" data-base-font="${fontSize}">${escapeHtml(id)}</text></g>`;
  }).join("");
  const external = activeExternalNodes.map((node, index) => {
    const point = centroids.get(node.id);
    const radius = 5 * initialPixelScale, dx = 7 * initialPixelScale, dy = 3 * initialPixelScale, fontSize = 10 * initialPixelScale;
    return `<g class="map-external-node" data-external-index="${index}"><circle cx="${point[0]}" cy="${point[1]}" r="${radius}" data-base-r="${radius}"></circle><text x="${point[0] + dx}" y="${point[1] + dy}" font-size="${fontSize}" data-point-x="${point[0]}" data-point-y="${point[1]}" data-base-dx="${dx}" data-base-dy="${dy}" data-base-font="${fontSize}">${escapeHtml(node.id)}</text><title>${escapeHtml(node.name)} · ${escapeHtml(node.type)}</title></g>`;
  }).join("");
  const markerSize = 7 * initialPixelScale;
  const definitions = `<clipPath id="basemap-clip"><rect x="${mapX}" y="${mapY}" width="${mapWidth}" height="${mapHeight}"></rect></clipPath>` + ["Electricity", "Natural gas", "Hydrogen", "CO2"].map((carrier) => `<marker id="arrow-${carrierKey(carrier)}" viewBox="0 0 10 10" refX="5" refY="5" markerUnits="userSpaceOnUse" markerWidth="${markerSize}" markerHeight="${markerSize}" data-base-marker="${markerSize}" orient="auto"><path d="M 0 0 L 10 5 L 0 10 z" fill="${carrierColor(carrier)}"></path></marker>`).join("");
  const attribution = mapMode === "light" ? "Basemap: Esri, HERE, Garmin" : mapMode === "osm" ? "© OpenStreetMap contributors" : mapMode === "satellite" ? "Imagery and borders: Esri" : "Local Netherlands geometry";
  element.innerHTML = `<div class="network-zoom" aria-label="Map zoom controls"><button type="button" data-network-zoom="in" title="Zoom in">+</button><button type="button" data-network-zoom="out" title="Zoom out">−</button><button type="button" data-network-zoom="reset" title="Reset to Netherlands">↺</button></div><svg viewBox="${initialView.x} ${initialView.y} ${initialView.width} ${initialView.height}" role="img" aria-label="Net interregional energy flows on a Europe-wide map"><defs>${definitions}</defs><g class="network-viewport"><g class="basemap-layer" clip-path="url(#basemap-clip)"></g>${paths}${flowPaths}${nodes}${external}</g></svg><span class="map-attribution">${attribution} · reset fits Netherlands; zoom out for Europe</span>`;
  const svg = element.querySelector("svg"), basemapLayer = svg.querySelector(".basemap-layer");
  let tileKey = "";
  const updateTiles = (view) => {
    if (mapMode === "conceptual") return;
    const northwest = unproject([view.x, view.y]), southeast = unproject([view.x + view.width, view.y + view.height]);
    const tileBounds = { minX: northwest[0], maxX: southeast[0], minY: southeast[1], maxY: northwest[1] };
    // Aim for ~2x the CSS resolution so 256 px tiles stay sharp, then back off if that needs too many.
    const renderedWidth = Math.max(320, svg.getBoundingClientRect().width || 900);
    const targetPixels = renderedWidth * 2 * Math.min(2, window.devicePixelRatio || 1);
    const longitudeSpan = Math.max(1e-6, tileBounds.maxX - tileBounds.minX);
    let zoom = Math.max(4, Math.min(MAX_TILE_ZOOM[mapMode] ?? 16, Math.round(Math.log2(targetPixels / 256 * 360 / longitudeSpan))));
    let descriptors = mapTileDescriptors(mapMode, tileBounds, zoom);
    while (descriptors.length > 150 && zoom > 4) { zoom -= 1; descriptors = mapTileDescriptors(mapMode, tileBounds, zoom); }
    const nextKey = `${zoom}:${descriptors.map((tile) => tile.url).join("|")}`;
    if (nextKey === tileKey) return;
    tileKey = nextKey; basemapLayer.innerHTML = mapTileLayer(mapMode, tileBounds, project, zoom);
    element.dataset.tileZoom = String(zoom); element.dataset.tileCount = String(descriptors.length);
  };
  const updateNodeScale = (view) => {
    // Exponent 1 keeps markers and labels at a constant on-screen size at every zoom level.
    const scaleFactor = view.width / initialView.width;
    element.querySelectorAll("[data-base-r]").forEach((circle) => circle.setAttribute("r", String(Number(circle.dataset.baseR) * scaleFactor)));
    element.querySelectorAll("[data-base-width]").forEach((path) => path.setAttribute("stroke-width", String(Number(path.dataset.baseWidth) * scaleFactor)));
    element.querySelectorAll("[data-base-marker]").forEach((marker) => {
      const size = Number(marker.dataset.baseMarker) * scaleFactor;
      marker.setAttribute("markerWidth", String(size)); marker.setAttribute("markerHeight", String(size));
    });
    element.querySelectorAll("[data-base-font]").forEach((label) => {
      const fontSize = Number(label.dataset.baseFont) * scaleFactor;
      label.setAttribute("font-size", String(fontSize));
      label.style.strokeWidth = `${fontSize * .18}`;
      label.setAttribute("x", String(Number(label.dataset.pointX) + Number(label.dataset.baseDx) * scaleFactor));
      label.setAttribute("y", String(Number(label.dataset.pointY) + Number(label.dataset.baseDy) * scaleFactor));
    });
    element.dataset.viewWidth = String(view.width); element.dataset.nodeScreenScale = "1";
  };
  installNetworkMapInteractions(svg, width, height, initialView, (view) => { updateTiles(view); updateNodeScale(view); });
  element.dataset.initialViewWidth = String(initialView.width);
  const connected = (id) => links.filter((link) => link.source === id || link.target === id);
  const selectElement = (target) => {
    element.querySelectorAll(".selected").forEach((item) => item.classList.remove("selected"));
    target.classList.add("selected");
  };
  element.querySelectorAll("[data-feature-index]").forEach((path) => path.addEventListener("click", () => {
    selectElement(path);
    const feature = geography.features[Number(path.dataset.featureIndex)];
    const id = `CL${feature.properties.cluster_id}`;
    showNetworkSelection(feature.properties.statnaam || id, [
      ["Cluster", clusterNames.get(id) || id], ["Map type", feature.properties.cluster_type === "Fixed_IC" ? "Industrial cluster" : "Municipality"], ["Active corridors", connected(id).length],
    ]);
  }));
  element.querySelectorAll("[data-cluster-id]").forEach((node) => node.addEventListener("click", () => {
    selectElement(node);
    const id = node.dataset.clusterId;
    showNetworkSelection(clusterNames.get(id) || id, [["Node", id], ["Type", clusterNames.has(id) ? "Industrial cluster" : "Regional cluster"], ["Active corridors", connected(id).length]]);
  }));
  element.querySelectorAll("[data-external-index]").forEach((nodeElement) => nodeElement.addEventListener("click", () => {
    selectElement(nodeElement);
    const node = activeExternalNodes[Number(nodeElement.dataset.externalIndex)];
    showNetworkSelection(node.name, [["Node", node.id], ["Type", node.type], ["Active corridors", connected(node.id).length]]);
  }));
  element.querySelectorAll("[data-flow-index]").forEach((flow) => flow.addEventListener("click", () => {
    selectElement(flow);
    const link = links[Number(flow.dataset.flowIndex)];
    showNetworkSelection(`${link.source} → ${link.target}`, [["Carrier", link.commodity], ["Net flow", `${formatNumber(link.value, 3)} ${link.unit}`], [`${link.source} → ${link.target}`, `${formatNumber(link.sourceToTarget, 3)} ${link.unit}`], [`${link.target} → ${link.source}`, `${formatNumber(link.targetToSource, 3)} ${link.unit}`]]);
  }));
}

function renderNetworkMap3D(links, geography, externalNodes = [], nodeDemand = [], nodeVres = [], nodeVresCapacity = [], nodeVresPotential = []) {
  const host = $("networkMap");
  const runId = state.selectedRun;
  if (!window.THREE) { showVisualizationError("networkMap", "Three.js could not be loaded"); return; }
  const darkMap = $("networkMapMode").value === "dark";
  host.className = `network-map network-3d ${darkMap ? "network-night" : ""}`;
  host.innerHTML = `<div id="network3dLabels" class="network-3d-labels"></div><div class="network-zoom" aria-label="3D map controls"><button type="button" data-network-zoom="in" title="Zoom in" aria-label="Zoom in"><i data-lucide="plus"></i></button><button type="button" data-network-zoom="out" title="Zoom out" aria-label="Zoom out"><i data-lucide="minus"></i></button><button type="button" data-network-zoom="reset" title="Fit network" aria-label="Fit network"><i data-lucide="scan"></i></button><button type="button" data-network-expand title="Expand map" aria-label="Expand map" aria-pressed="false"><i data-lucide="maximize"></i></button></div><div class="network-3d-heading"><span>${escapeHtml($("network3dBars").selectedOptions[0].textContent)}</span><b>${escapeHtml($("networkYear").value)} · ${escapeHtml($("commoditySelect").value)}</b></div><div id="network3dTooltip" class="network-3d-tooltip" hidden></div>`;
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(darkMap ? 0x191c1d : 0xf5f8f6);
  const camera = new THREE.PerspectiveCamera(42, 1, .1, 500);
  const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: false, preserveDrawingBuffer: true });
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
  renderer.outputEncoding = THREE.sRGBEncoding;
  renderer.domElement.setAttribute("aria-label", "3D energy network with production, demand and transfer flows");
  host.prepend(renderer.domElement);
  scene.add(new THREE.HemisphereLight(0xffffff, 0x8fa49d, 1.35));
  const directionalLight = new THREE.DirectionalLight(0xffffff, .8); directionalLight.position.set(-20, 45, 25); scene.add(directionalLight);

  const bounds = EUROPE_MAP_BOUNDS;
  const mercatorY = (latitude) => Math.asinh(Math.tan(latitude * Math.PI / 180));
  const minMercatorY = mercatorY(bounds.minY), maxMercatorY = mercatorY(bounds.maxY), worldWidth = 110, worldDepth = worldWidth * (maxMercatorY - minMercatorY) / ((bounds.maxX - bounds.minX) * Math.PI / 180);
  const toScene = ([longitude, latitude], elevation = 0) => new THREE.Vector3((longitude - bounds.minX) / (bounds.maxX - bounds.minX) * worldWidth - worldWidth / 2, elevation, worldDepth / 2 - (mercatorY(latitude) - minMercatorY) / (maxMercatorY - minMercatorY) * worldDepth);
  const mapSurfaceElevation = -.035, boundaryElevation = mapSurfaceElevation + .001;
  const planeMaterial = new THREE.MeshStandardMaterial({ color: darkMap ? 0x202426 : 0xdfe9e5, roughness: .95, metalness: 0 });
  const plane = new THREE.Mesh(new THREE.PlaneGeometry(worldWidth, worldDepth), planeMaterial); plane.rotation.x = -Math.PI / 2; plane.position.y = -.08; scene.add(plane);
  const mapMode = $("networkMapMode").value;
  const mapAttribution = mapMode === "light" || mapMode === "dark" ? "Basemap: Esri, HERE, Garmin" : mapMode === "osm" ? "© OpenStreetMap contributors" : mapMode === "satellite" ? "Imagery: Esri" : "Local Netherlands geometry on Europe canvas";
  host.insertAdjacentHTML("beforeend", `<span class="map-attribution">${mapAttribution}</span>`);
  const textureLoader = new THREE.TextureLoader(); textureLoader.setCrossOrigin("anonymous");
  const tileGroup = new THREE.Group(); scene.add(tileGroup);
  const pendingTileGroups = new Set();
  const disposeTileGroup = group => group.children.slice().forEach(mesh => { group.remove(mesh); mesh.geometry.dispose(); mesh.material.map?.dispose(); mesh.material.dispose(); });
  let tileKey = "", pendingTileKey = "", tileGeneration = 0;
  const clearTileSet = () => {
    tileGroup.children.slice().forEach((mesh) => { tileGroup.remove(mesh); mesh.geometry.dispose(); mesh.material.map?.dispose(); mesh.material.dispose(); });
  };
  const addTileSet = (tileBounds, zoom, elevation) => {
    const descriptors = mapTileDescriptors(mapMode, tileBounds, zoom);
    const nextKey = `${zoom}:${descriptors.map((tile) => tile.url).join("|")}`;
    if (nextKey === tileKey || nextKey === pendingTileKey || !descriptors.length) return;
    pendingTileKey = nextKey; tileGeneration += 1; const generation = tileGeneration;
    pendingTileGroups.forEach(disposeTileGroup); pendingTileGroups.clear();
    const pendingGroup = new THREE.Group(); let remaining = descriptors.length;
    pendingTileGroups.add(pendingGroup);
    host.dataset.requestedTileZoom = String(zoom); host.dataset.requestedTileCount = String(descriptors.length);
    const finishTile = () => {
      remaining -= 1;
      if (remaining || generation !== tileGeneration) return;
      clearTileSet();
      pendingGroup.children.slice().forEach((mesh) => tileGroup.add(mesh));
      pendingTileGroups.delete(pendingGroup);
      tileKey = nextKey; pendingTileKey = "";
      host.dataset.tileZoom = String(zoom); host.dataset.tileCount = String(descriptors.length);
    };
    descriptors.forEach((tile) => {
      const northwest = toScene(tile.northwest, elevation), southeast = toScene(tile.southeast, elevation);
      const geometry = new THREE.PlaneGeometry(Math.abs(southeast.x - northwest.x), Math.abs(southeast.z - northwest.z));
      const material = new THREE.MeshBasicMaterial({ color: 0xffffff, transparent: true, opacity: mapMode === "satellite" ? .92 : .96 });
      const mesh = new THREE.Mesh(geometry, material); mesh.rotation.x = -Math.PI / 2; mesh.position.set((northwest.x + southeast.x) / 2, elevation, (northwest.z + southeast.z) / 2); pendingGroup.add(mesh);
      textureLoader.load(tile.url, (texture) => { if (generation !== tileGeneration) { texture.dispose(); return; } texture.encoding = THREE.sRGBEncoding; texture.minFilter = THREE.LinearFilter; texture.magFilter = THREE.LinearFilter; material.map = texture; material.needsUpdate = true; finishTile(); }, undefined, finishTile);
    });
  };

  const coordinates = new Map();
  const clusterCoordinates = new Map();
  const nodeLabels = new Map(externalNodes.map((node) => [node.id, node.name || node.id]));
  const showMunicipalities = $("networkMunicipalities").checked;
  let municipalityBoundaryCount = 0;
  geography.features.forEach((feature) => {
    const id = `CL${feature.properties.cluster_id}`;
    clusterCoordinates.set(id, [...(clusterCoordinates.get(id) || []), ...flattenCoordinates(feature.geometry.coordinates)]);
    if (feature.properties.cluster_type === "Fixed_IC") nodeLabels.set(id, feature.properties.statnaam || id);
    const rings = feature.geometry.type === "Polygon" ? feature.geometry.coordinates : feature.geometry.coordinates.flat();
    showMunicipalities && rings.forEach((ring) => {
      const geometry = new THREE.BufferGeometry().setFromPoints(ring.map((point) => toScene(point, boundaryElevation)));
      scene.add(new THREE.Line(geometry, new THREE.LineBasicMaterial({ color: darkMap ? 0x718582 : 0x8aa69d, transparent: true, opacity: darkMap ? .18 : .4 })));
      municipalityBoundaryCount += 1;
    });
  });
  host.dataset.municipalityOverlay = String(showMunicipalities); host.dataset.municipalityBoundaryCount = String(municipalityBoundaryCount);
  clusterCoordinates.forEach((points, id) => {
    const center = points.reduce((sum, point) => [sum[0] + point[0], sum[1] + point[1]], [0, 0]).map((value) => value / points.length);
    coordinates.set(id, center);
  });
  externalNodes.forEach((node) => coordinates.set(node.id, [Number(node.longitude), Number(node.latitude)]));
  const barMode = $("network3dBars").value;
  const metric = barMode === "demand" ? "demand" : "vres";
  const vresMeasure = barMode;
  const vresCategories = ["Solar", "Wind Onshore", "Wind Offshore"];
  const selectedVresRows = vresMeasure === "potential" ? nodeVresPotential : vresMeasure === "capacity" ? nodeVresCapacity : nodeVres;
  const metricRows = metric === "vres"
    ? selectedVresRows.map((row) => ({ id: row.id, category: row.category, value: Number(vresMeasure === "potential" ? row.potential : vresMeasure === "capacity" ? row.capacity : row.generation), unit: row.unit }))
    : nodeDemand.map((row) => ({ id: row.id, category: "Demand", value: Number(row.demand), unit: row.unit }));
  const activeIds = new Set([...links.flatMap((link) => [link.source, link.target]), ...metricRows.map((row) => row.id), ...externalNodes.filter(node => node.alwaysVisible).map(node => node.id)]);
  const nodePositions = new Map([...activeIds].filter(id => coordinates.has(id)).map(id => [id, toScene(coordinates.get(id), mapSurfaceElevation + .012)]));
  const activePositions = [...activeIds].map((id) => coordinates.has(id) ? toScene(coordinates.get(id)) : null).filter(Boolean);
  const activeCoordinates = [...activeIds].map((id) => coordinates.get(id)).filter(Boolean);
  const landActivePositions = [...activeIds].filter((id) => id.startsWith("CL")).map((id) => coordinates.has(id) ? toScene(coordinates.get(id)) : null).filter(Boolean);
  const framingPositions = landActivePositions.length ? landActivePositions : activePositions;
  const dataBounds = framingPositions.length ? {
    minX: Math.min(...framingPositions.map((point) => point.x)), maxX: Math.max(...framingPositions.map((point) => point.x)),
    minZ: Math.min(...framingPositions.map((point) => point.z)), maxZ: Math.max(...framingPositions.map((point) => point.z)),
  } : { minX: -worldWidth / 2, maxX: worldWidth / 2, minZ: -worldDepth / 2, maxZ: worldDepth / 2 };
  const dataSpan = Math.max(8, dataBounds.maxX - dataBounds.minX, dataBounds.maxZ - dataBounds.minZ);
  const maximumMetric = Math.max(1, ...metricRows.map((row) => row.value));
  const bars = [], baseBarWidth = .16, barScale = .3;
  metricRows.forEach((row) => {
    const coordinate = coordinates.get(row.id); if (!coordinate) return;
    const height = dataSpan * (.012 + .17 * Math.sqrt(Math.max(0, row.value) / maximumMetric)), position = toScene(coordinate);
    const categoryIndex = metric === "vres" ? vresCategories.indexOf(row.category) : 1;
    const vresColors = { Solar: 0xf4bc51, "Wind Onshore": 0x65d6cb, "Wind Offshore": 0x75aaff };
    const color = new THREE.Color(metric === "vres" ? vresColors[row.category] : 0x2b9a84);
    const mesh = new THREE.Mesh(new THREE.BoxGeometry(baseBarWidth, height, baseBarWidth), new THREE.MeshBasicMaterial({ color, transparent: true, opacity: .9 }));
    mesh.position.set(position.x, height / 2, position.z); mesh.scale.set(barScale, .001, barScale); mesh.userData = { kind: "bar", id: row.id, category: row.category, value: row.value, unit: row.unit, targetHeight: height, baseX: position.x, categoryIndex }; scene.add(mesh); bars.push(mesh);
  });
  const barSpacing = baseBarWidth * barScale + .035;
  bars.forEach((bar) => { bar.position.x = bar.userData.baseX + (bar.userData.categoryIndex - 1) * barSpacing; });
  host.dataset.barScale = String(barScale); host.dataset.barSpacing = String(barSpacing); host.dataset.barOpacity = ".9";
  const mapLabels = [], labelHost = $("network3dLabels");
  const nodeHitTargets = [];
  const nodePoints = new THREE.Points(new THREE.BufferGeometry().setFromPoints([...nodePositions.values()]), new THREE.PointsMaterial({ color: darkMap ? 0xe2f3ec : 0x224d40, size: 5, sizeAttenuation: false, depthTest: false }));
  nodePoints.renderOrder = 2; scene.add(nodePoints);
  const connected = (id) => links.filter((link) => link.source === id || link.target === id);
  const showNodeDetails = (id) => {
    const nodeMetrics = metricRows.filter((row) => row.id === id);
    const facts = [["Node", id], ["Type", id === "NL" ? "National node" : id.startsWith("NS") ? "Offshore hub" : id === "EU" ? "External market" : "Regional node"], ["Active corridors", connected(id).filter(link => Number(link.value) > 1e-9).length], ...nodeMetrics.map((row) => [row.category, `${formatNumber(row.value, 3)} ${row.unit}`])];
    showNetworkSelection(nodeLabels.get(id) || id, facts);
    labelHost.querySelectorAll(".selected").forEach((label) => label.classList.remove("selected"));
    labelHost.querySelector(`[data-node-id="${CSS.escape(id)}"]`)?.classList.add("selected");
  };
  [...activeIds].forEach((id) => {
    const coordinate = coordinates.get(id); if (!coordinate) return;
    const position = nodePositions.get(id);
    const element = document.createElement("button"); element.type = "button"; element.className = `network-3d-node-label ${id.startsWith("NS") || id === "EU" ? "external" : ""}`; element.textContent = id; element.title = `${nodeLabels.get(id) || id} · show details`; element.dataset.nodeId = id; element.addEventListener("click", () => showNodeDetails(id));
    labelHost.append(element); mapLabels.push({ element, position });
    if (id === "NL") element.textContent = "Netherlands";
    const hitTarget = new THREE.Mesh(new THREE.SphereGeometry(.22, 10, 10), new THREE.MeshBasicMaterial({ transparent: true, opacity: 0, depthWrite: false }));
    hitTarget.position.copy(position); hitTarget.userData = { kind: "node", id }; scene.add(hitTarget); nodeHitTargets.push(hitTarget);
  });
  const categoryCounts = Object.fromEntries(vresCategories.map((category) => [category, metricRows.filter((row) => row.category === category).length]));
  host.dataset.provider = mapMode; host.dataset.metric = metric; host.dataset.vresMeasure = vresMeasure; host.dataset.metricNodes = String(new Set(metricRows.map((row) => row.id)).size); host.dataset.barCount = String(bars.length); host.dataset.labelCount = String([...activeIds].filter((id) => coordinates.has(id)).length); host.dataset.categoryCounts = JSON.stringify(categoryCounts);
  host.dataset.barGeometry = "box"; host.dataset.nodeMarkerGeometry = "point";

  const maximumFlow = Math.max(1, ...links.map((link) => Number(link.value)));
  // Corridor thickness follows installed transfer capacity (falls back to flow if a dataset has no capacity data).
  const hasCapacityData = links.some((link) => Number(link.capacity) > 0);
  const maximumCapacity = Math.max(1, ...links.map((link) => Number(link.capacity) || 0));
  document.querySelector(".network-legend .flow-size + b").textContent = hasCapacityData ? "Width = transfer capacity" : "Width = net flow";
  const FLOW_VISIBILITY_RATIO = 1e-4;
  const flowParticles = [], flowHitTargets = [], corridors = [];
  links.forEach((link, index) => {
    const sourceCoordinate = coordinates.get(link.source), targetCoordinate = coordinates.get(link.target); if (!sourceCoordinate || !targetCoordinate) return;
    const carrierIndex = { Electricity: 0, "Natural gas": 1, Hydrogen: 2, CO2: 3 }[link.commodity] ?? 4;
    const flowValue = Math.max(0, Number(link.value) || 0);
    const flowRatio = Math.sqrt(flowValue / maximumFlow);
    const capacityRatio = hasCapacityData ? Math.sqrt(Math.max(0, Number(link.capacity) || 0) / maximumCapacity) : flowRatio;
    const radius = .012 + .034 * capacityRatio;
    const source = nodePositions.get(link.source), target = nodePositions.get(link.target);
    const midpoint = source.clone().lerp(target, .5);
    midpoint.y += Math.min(.65, source.distanceTo(target) * .07) + carrierIndex * .025;
    const curve = new THREE.QuadraticBezierCurve3(source, midpoint, target);
    const material = new THREE.MeshStandardMaterial({ color: flowValue > 1e-9 ? carrierColor(link.commodity) : "#708781", roughness: .48, metalness: .08, transparent: true, opacity: flowValue > 1e-9 ? .68 : .4 });
    const corridor = new THREE.Mesh(new THREE.TubeGeometry(curve, 24, radius * .6, 6, false), material);
    const basePositions = corridor.geometry.attributes.position.array.slice(), centers = new Float32Array(basePositions.length);
    for (let segment = 0; segment <= 24; segment += 1) {
      const center = curve.getPointAt(segment / 24);
      for (let vertex = 0; vertex <= 6; vertex += 1) center.toArray(centers, (segment * 7 + vertex) * 3);
    }
    corridor.userData = { link, curve, basePositions, centers }; scene.add(corridor); corridors.push(corridor);
    const flowHit = new THREE.Mesh(new THREE.TubeGeometry(curve, 24, Math.max(.08, radius * 3), 6, false), new THREE.MeshBasicMaterial({ transparent: true, opacity: 0, depthWrite: false }));
    flowHit.userData = { kind: "flow", link }; scene.add(flowHit); flowHitTargets.push(flowHit);
    // A near-zero flow gets no animated indicator; only corridors actually carrying flow do.
    if (flowValue <= maximumFlow * FLOW_VISIBILITY_RATIO) return;
    const dashRadius = Math.max(.028, .02 + flowRatio * .05), dashLength = dashRadius * 3.6;
    const dash = new THREE.Mesh(new THREE.CylinderGeometry(dashRadius, dashRadius, dashLength, 8), new THREE.MeshBasicMaterial({ color: carrierColor(link.commodity) }));
    dash.quaternion.setFromUnitVectors(new THREE.Vector3(0, 1, 0), new THREE.Vector3().subVectors(target, source).normalize());
    dash.position.copy(source); scene.add(dash); flowParticles.push({ mesh: dash, source, target, curve, phase: (index * .173) % 1, speed: .07 + .05 * flowRatio });
  });
  host.dataset.corridorCount = String(links.length); host.dataset.flowParticleCount = String(flowParticles.length);

  const nationalCorners = [NETHERLANDS_MAP_BOUNDS.minX, NETHERLANDS_MAP_BOUNDS.maxX].flatMap(longitude => [NETHERLANDS_MAP_BOUNDS.minY, NETHERLANDS_MAP_BOUNDS.maxY].map(latitude => toScene([longitude, latitude], mapSurfaceElevation + .012)));
  const nationalSphere = new THREE.Box3().setFromPoints(nationalCorners).getBoundingSphere(new THREE.Sphere());
  const initialTarget = nationalSphere.center.clone();
  const nationalViewDistance = () => {
    const aspect = Math.max(.1, host.clientWidth / Math.max(1, host.clientHeight));
    const verticalHalfFov = THREE.MathUtils.degToRad(camera.fov / 2);
    const halfFov = Math.min(verticalHalfFov, Math.atan(Math.tan(verticalHalfFov) * aspect));
    return nationalSphere.radius / Math.sin(halfFov) * 1.08;
  };
  const initialDistance = nationalViewDistance();
  const minimumDistance = Math.max(.8, dataSpan * .16);
  const orbit = { target: initialTarget.clone(), distance: initialDistance, yaw: -.12, pitch: .88 };
  if (state.network3dCamera?.run === runId) {
    const savedCamera = state.network3dCamera;
    orbit.target.copy(savedCamera.target);
    orbit.distance = Math.max(minimumDistance, Math.min(180, savedCamera.distance));
    orbit.yaw = savedCamera.yaw;
    orbit.pitch = savedCamera.pitch;
  }
  const resetOrbit = () => { orbit.target.copy(initialTarget); orbit.distance = nationalViewDistance(); orbit.yaw = -.12; orbit.pitch = .88; };
  let geometryScale = 1;
  const updateGeometryScale = () => {
    const nextScale = Math.pow(orbit.distance / initialDistance, 1.15);
    if (nextScale === geometryScale) return;
    geometryScale = nextScale;
    bars.forEach(bar => {
      bar.scale.x = barScale * geometryScale; bar.scale.z = barScale * geometryScale;
      bar.position.x = bar.userData.baseX + (bar.userData.categoryIndex - 1) * barSpacing * geometryScale;
    });
    corridors.forEach(corridor => {
      const positions = corridor.geometry.attributes.position;
      const { basePositions, centers } = corridor.userData;
      for (let index = 0; index < positions.array.length; index += 1) positions.array[index] = centers[index] + (basePositions[index] - centers[index]) * geometryScale;
      positions.needsUpdate = true; corridor.geometry.computeBoundingSphere();
    });
    flowParticles.forEach(particle => particle.mesh.scale.setScalar(geometryScale));
    nodeHitTargets.forEach(target => target.scale.setScalar(orbit.distance / initialDistance));
    host.dataset.geometryScale = String(geometryScale);
  };
  const sceneToGeographic = (x, z) => [
    bounds.minX + (x + worldWidth / 2) / worldWidth * (bounds.maxX - bounds.minX),
    Math.atan(Math.sinh(minMercatorY + (worldDepth / 2 - z) / worldDepth * (maxMercatorY - minMercatorY))) * 180 / Math.PI,
  ];
  const visibleGroundBounds = (elevation) => {
    const minSceneX = -worldWidth / 2, maxSceneX = worldWidth / 2;
    const minSceneZ = -worldDepth / 2, maxSceneZ = worldDepth / 2;
    const points = [];
    const mapEdgeIntersection = (direction) => {
      const candidates = [];
      for (const x of [minSceneX, maxSceneX]) if (Math.abs(direction.x) > 1e-8) {
        const distance = (x - camera.position.x) / direction.x, z = camera.position.z + distance * direction.z;
        if (distance > 0 && z >= minSceneZ && z <= maxSceneZ) candidates.push({ distance, x, z });
      }
      for (const z of [minSceneZ, maxSceneZ]) if (Math.abs(direction.z) > 1e-8) {
        const distance = (z - camera.position.z) / direction.z, x = camera.position.x + distance * direction.x;
        if (distance > 0 && x >= minSceneX && x <= maxSceneX) candidates.push({ distance, x, z });
      }
      return candidates.sort((a, b) => a.distance - b.distance)[0];
    };
    for (const [x, y] of [[-1, -1], [0, -1], [1, -1], [-1, 0], [1, 0], [-1, 1], [0, 1], [1, 1]]) {
      const point = new THREE.Vector3(x, y, .5).unproject(camera);
      const direction = point.sub(camera.position).normalize();
      const distance = direction.y < -1e-8 ? (elevation - camera.position.y) / direction.y : -1;
      if (distance > 0) {
        points.push({ x: camera.position.x + direction.x * distance, z: camera.position.z + direction.z * distance });
      } else {
        const edge = mapEdgeIntersection(direction); if (edge) points.push(edge);
      }
    }
    if (!points.length) return bounds;
    const geographic = points.map((point) => sceneToGeographic(
      Math.max(minSceneX, Math.min(maxSceneX, point.x)),
      Math.max(minSceneZ, Math.min(maxSceneZ, point.z)),
    ));
    const longitudes = geographic.map((point) => point[0]), latitudes = geographic.map((point) => point[1]);
    const longitudeMargin = Math.max(.08, (Math.max(...longitudes) - Math.min(...longitudes)) * .04);
    const latitudeMargin = Math.max(.06, (Math.max(...latitudes) - Math.min(...latitudes)) * .04);
    return {
      minX: Math.max(bounds.minX, Math.min(...longitudes) - longitudeMargin),
      maxX: Math.min(bounds.maxX, Math.max(...longitudes) + longitudeMargin),
      minY: Math.max(bounds.minY, Math.min(...latitudes) - latitudeMargin),
      maxY: Math.min(bounds.maxY, Math.max(...latitudes) + latitudeMargin),
    };
  };
  const updateTiles = () => {
    if (mapMode === "conceptual") return;
    const tileBounds = visibleGroundBounds(mapSurfaceElevation);
    const baseTileZoom = mapMode === "satellite" ? 8 : 7;
    let zoom = Math.max(4, Math.min(mapMode === "satellite" ? 18 : 16, baseTileZoom + Math.ceil(Math.log2(initialDistance / orbit.distance))));
    while (zoom > 4 && mapTileDescriptors(mapMode, tileBounds, zoom).length > 256) zoom -= 1;
    host.dataset.visibleTileBounds = JSON.stringify(tileBounds);
    addTileSet(tileBounds, zoom, mapSurfaceElevation);
  };
  const updateCamera = (refreshTiles = true) => {
    const horizontal = Math.cos(orbit.pitch) * orbit.distance;
    camera.position.set(orbit.target.x + Math.sin(orbit.yaw) * horizontal, orbit.target.y + Math.sin(orbit.pitch) * orbit.distance, orbit.target.z + Math.cos(orbit.yaw) * horizontal);
    camera.lookAt(orbit.target);
    camera.updateMatrixWorld();
    updateGeometryScale();
    host.dataset.cameraDistance = String(orbit.distance); host.dataset.minimumCameraDistance = String(minimumDistance); host.dataset.cameraPitch = String(orbit.pitch);
    if (refreshTiles) updateTiles();
  };
  updateCamera();
  const resize = () => { const rect = host.getBoundingClientRect(); renderer.setSize(rect.width, rect.height, false); camera.aspect = rect.width / Math.max(1, rect.height); camera.updateProjectionMatrix(); updateTiles(); };
  const resizeObserver = new ResizeObserver(resize); resizeObserver.observe(host); resize();
  const expand = host.querySelector("[data-network-expand]");
  expand.addEventListener("click", () => { expand.setAttribute("aria-pressed", String(host.classList.toggle("energy-map-expanded"))); resize(); });
  const collapse = event => { if (event.key === "Escape") { host.classList.remove("energy-map-expanded"); expand.setAttribute("aria-pressed", "false"); resize(); } };
  document.addEventListener("keydown", collapse);

  let drag = null, moved = false, hoveredObject = null;
  const tooltip = $("network3dTooltip"), pointer = new THREE.Vector2(), raycaster = new THREE.Raycaster();
  renderer.domElement.addEventListener("pointerdown", (event) => { drag = { x: event.clientX, y: event.clientY, yaw: orbit.yaw, pitch: orbit.pitch, target: orbit.target.clone(), pan: event.shiftKey || event.button === 2 }; moved = false; renderer.domElement.setPointerCapture(event.pointerId); });
  renderer.domElement.addEventListener("pointermove", (event) => {
    const rect = renderer.domElement.getBoundingClientRect(); pointer.set((event.clientX - rect.left) / rect.width * 2 - 1, -(event.clientY - rect.top) / rect.height * 2 + 1);
    if (drag) {
      const dx = event.clientX - drag.x, dy = event.clientY - drag.y; moved ||= Math.abs(dx) + Math.abs(dy) > 3;
      if (drag.pan) { const factor = orbit.distance / 650; orbit.target.set(drag.target.x - dx * factor, 0, drag.target.z - dy * factor); }
      else { orbit.yaw = drag.yaw - dx * .006; orbit.pitch = Math.max(.22, Math.min(1.25, drag.pitch + dy * .004)); }
      updateCamera(); return;
    }
    raycaster.setFromCamera(pointer, camera); hoveredObject = raycaster.intersectObjects(bars, false)[0]?.object || raycaster.intersectObjects(nodeHitTargets, false)[0]?.object || raycaster.intersectObjects(flowHitTargets, false)[0]?.object || null;
    if (hoveredObject) { const data = hoveredObject.userData, text = data.kind === "flow" ? `${data.link.source} → ${data.link.target} · ${data.link.commodity}: ${formatNumber(data.link.value, 2)} ${data.link.unit}` : data.kind === "node" ? `${nodeLabels.get(data.id) || data.id} · ${connected(data.id).length} corridors` : `${data.id} · ${data.category}: ${formatNumber(data.value, 2)} ${data.unit}`; tooltip.hidden = false; tooltip.style.left = `${event.clientX - rect.left + 14}px`; tooltip.style.top = `${event.clientY - rect.top + 14}px`; tooltip.textContent = text; renderer.domElement.style.cursor = "pointer"; }
    else { tooltip.hidden = true; renderer.domElement.style.cursor = "grab"; }
  });
  renderer.domElement.addEventListener("pointerup", (event) => { if (!moved && hoveredObject) { const data = hoveredObject.userData; if (data.kind === "flow") { const link = data.link; showNetworkSelection(`${link.source} → ${link.target}`, [["Carrier", link.commodity], ["Net flow", `${formatNumber(link.value, 3)} ${link.unit}`], [`${link.source} → ${link.target}`, `${formatNumber(link.sourceToTarget, 3)} ${link.unit}`], [`${link.target} → ${link.source}`, `${formatNumber(link.targetToSource, 3)} ${link.unit}`]]); } else if (data.kind === "node") showNodeDetails(data.id); else showNetworkSelection(data.id, [[data.category, `${formatNumber(data.value, 3)} ${data.unit}`], ["Node corridors", connected(data.id).length], ["View", metric === "vres" ? "3D VRES bar" : "3D demand bar"]]); } drag = null; renderer.domElement.releasePointerCapture(event.pointerId); });
  renderer.domElement.addEventListener("contextmenu", (event) => event.preventDefault());
  const groundPlane = new THREE.Plane(new THREE.Vector3(0, 1, 0), -mapSurfaceElevation);
  const cursorGroundPoint = (clientX, clientY) => {
    const rect = renderer.domElement.getBoundingClientRect();
    const cursor = new THREE.Vector2((clientX - rect.left) / rect.width * 2 - 1, -(clientY - rect.top) / rect.height * 2 + 1);
    raycaster.setFromCamera(cursor, camera);
    return raycaster.ray.intersectPlane(groundPlane, new THREE.Vector3());
  };
  renderer.domElement.addEventListener("wheel", (event) => {
    event.preventDefault();
    const anchor = cursorGroundPoint(event.clientX, event.clientY);
    const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? host.clientHeight : 1);
    orbit.distance = Math.max(minimumDistance, Math.min(180, orbit.distance * Math.exp(Math.max(-240, Math.min(240, delta)) * .0015)));
    updateCamera(false);
    const shifted = cursorGroundPoint(event.clientX, event.clientY);
    if (anchor && shifted) orbit.target.add(anchor.sub(shifted));
    updateCamera();
  }, { passive: false });
  host.querySelectorAll("[data-network-zoom]").forEach((button) => button.addEventListener("click", () => { if (button.dataset.networkZoom === "reset") resetOrbit(); else orbit.distance *= button.dataset.networkZoom === "in" ? .7 : 1.28; orbit.distance = Math.max(minimumDistance, Math.min(180, orbit.distance)); updateCamera(); }));

  const started = performance.now(); let animationFrame = 0;
  let lastAnimationTime = started, flowTime = 0;
  const animate = (now) => { const progress = Math.min(1, (now - started) / 850), eased = 1 - (1 - progress) ** 3; bars.forEach((bar) => { bar.scale.y = Math.max(.001, eased * geometryScale); bar.position.y = bar.userData.targetHeight * bar.scale.y / 2; }); if (!state.networkPaused) flowTime += Math.min(100, now - lastAnimationTime) * .001; lastAnimationTime = now; flowParticles.forEach((particle) => { const travel = (particle.phase + flowTime * particle.speed) % 1; particle.mesh.position.copy(particle.curve.getPointAt(travel)); particle.mesh.quaternion.setFromUnitVectors(new THREE.Vector3(0, 1, 0), particle.curve.getTangentAt(travel)); }); renderer.render(scene, camera); const rect = renderer.domElement.getBoundingClientRect(); mapLabels.forEach((label) => { const projected = label.position.clone().project(camera), visible = projected.z > -1 && projected.z < 1 && Math.abs(projected.x) < 1.08 && Math.abs(projected.y) < 1.08; label.element.hidden = !visible; if (visible) { label.element.style.left = `${(projected.x * .5 + .5) * rect.width}px`; label.element.style.top = `${(-projected.y * .5 + .5) * rect.height}px`; label.element.style.transform = "translate(-50%, 8px)"; } }); host.dataset.labelScreenScale = "1"; animationFrame = requestAnimationFrame(animate); };
  animationFrame = requestAnimationFrame(animate);
  state.network3dView = { run: runId, camera, orbit, cursorGroundPoint, bars, corridors, renderer, nodePositions, nodePoints, nationalCorners };
  state.network3dCleanup = () => {
    state.network3dCamera = { run: runId, target: orbit.target.clone(), distance: orbit.distance, yaw: orbit.yaw, pitch: orbit.pitch };
    tileGeneration += 1; pendingTileGroups.forEach(disposeTileGroup); pendingTileGroups.clear(); cancelAnimationFrame(animationFrame); resizeObserver.disconnect(); document.removeEventListener("keydown", collapse); scene.traverse((object) => { object.geometry?.dispose(); if (object.material) { const materials = Array.isArray(object.material) ? object.material : [object.material]; materials.forEach((material) => { material.map?.dispose(); material.dispose(); }); } }); renderer.dispose(); state.network3dView = null;
  };
  showNetworkSelection(activeIds.has("NL") ? "Netherlands and EU" : "Regional energy system", [["Nodes", activeIds.size], ["Active corridors", links.filter(link => Number(link.value) > 1e-9).length], ["Metric", $("network3dBars").selectedOptions[0].textContent]]);
  renderIcons();
}

function showNetworkSelection(title, facts) {
  $("networkSelection").innerHTML = `<div><p class="eyebrow">Selected map item</p><h3>${escapeHtml(title)}</h3></div><dl>${facts.map(([label, value]) => `<div><dt>${escapeHtml(label)}</dt><dd>${escapeHtml(value)}</dd></div>`).join("")}</dl>`;
}

function installNetworkMapInteractions(svg, baseWidth, baseHeight, initialView = { x: 0, y: 0, width: baseWidth, height: baseHeight }, onViewChange = () => {}) {
  let view = { ...initialView };
  let drag = null;
  const apply = () => { svg.setAttribute("viewBox", `${view.x} ${view.y} ${view.width} ${view.height}`); onViewChange(view); };
  const zoom = (factor, clientX = null, clientY = null) => {
    const bounds = svg.getBoundingClientRect();
    const ratioX = clientX == null ? .5 : (clientX - bounds.left) / bounds.width;
    const ratioY = clientY == null ? .5 : (clientY - bounds.top) / bounds.height;
    const newWidth = Math.max(baseWidth / 640, Math.min(baseWidth, view.width * factor));
    const newHeight = newWidth * baseHeight / baseWidth;
    view.x = Math.max(0, Math.min(baseWidth - newWidth, view.x + (view.width - newWidth) * ratioX));
    view.y = Math.max(0, Math.min(baseHeight - newHeight, view.y + (view.height - newHeight) * ratioY));
    view.width = newWidth; view.height = newHeight; apply();
  };
  svg.addEventListener("wheel", (event) => { event.preventDefault(); zoom(event.deltaY < 0 ? .82 : 1.22, event.clientX, event.clientY); }, { passive: false });
  svg.addEventListener("pointerdown", (event) => { if (event.button !== 0) return; drag = { x: event.clientX, y: event.clientY, view: { ...view } }; });
  svg.addEventListener("pointermove", (event) => {
    if (!drag) return;
    const bounds = svg.getBoundingClientRect();
    const dx = (event.clientX - drag.x) * drag.view.width / bounds.width;
    const dy = (event.clientY - drag.y) * drag.view.height / bounds.height;
    if (Math.abs(dx) + Math.abs(dy) > 2) state.networkDraggedUntil = Date.now() + 120;
    view.x = Math.max(0, Math.min(baseWidth - view.width, drag.view.x - dx));
    view.y = Math.max(0, Math.min(baseHeight - view.height, drag.view.y - dy)); apply();
  });
  svg.addEventListener("pointerup", () => { drag = null; });
  svg.parentElement.querySelectorAll("[data-network-zoom]").forEach((button) => button.addEventListener("click", () => {
    if (button.dataset.networkZoom === "reset") { view = { ...initialView }; apply(); }
    else zoom(button.dataset.networkZoom === "in" ? .72 : 1.38);
  }));
  apply();
}

function toggleNetworkAnimation() {
  state.networkPaused = !state.networkPaused;
  $("networkMap").classList.toggle("regional-flow-paused", state.networkPaused);
  $("networkPlay").innerHTML = `<i data-lucide="${state.networkPaused ? "play" : "pause"}"></i>${state.networkPaused ? "Play flows" : "Pause flows"}`;
  renderIcons();
}

function renderTable(id, rows, columns, digits = 3) {
  const element = $(id);
  if (!rows.length) { element.innerHTML = '<div class="loading-block">No data available</div>'; return; }
  const cell = (row, [key, , format, assetKey]) => {
    const text = typeof row[key] === "number" ? formatNumber(row[key], digits) : escapeHtml(format === "literal" ? row[key] : cleanName(row[key]));
    const asset = assetKey ? row[assetKey] : "";
    return asset ? `<button class="table-link" type="button" data-review-asset="${escapeHtml(asset)}" title="Open ${escapeHtml(asset)}">${text}</button>` : text;
  };
  element.innerHTML = `<table><thead><tr>${columns.map(([, label]) => `<th>${label}</th>`).join("")}</tr></thead><tbody>${rows.map((row) => `<tr>${columns.map((column) => `<td>${cell(row, column)}</td>`).join("")}</tr>`).join("")}</tbody></table>`;
}

function fillSelect(id, values, selected, label = String) {
  $(id).innerHTML = values.map((value) => `<option value="${escapeHtml(value)}" ${value === selected ? "selected" : ""}>${escapeHtml(label(value))}</option>`).join("");
}
function setting(rows, name) { return rows.find((row) => row.attribute === name)?.value ?? "-"; }
const solverSettingDescriptions = {
  Method: "Optimization algorithm. 2 selects barrier; -1 lets the solver choose.",
  Threads: "Maximum CPU threads available to the optimizer.",
  Presolve: "Controls model reductions before optimization; -1 is automatic.",
  Crossover: "Builds a basic solution after barrier; 0 disables it.",
  BarHomogeneous: "Uses homogeneous barrier to improve infeasibility detection.",
  BarConvTol: "Barrier convergence tolerance; smaller values demand tighter convergence.",
  FeasibilityTol: "Allowed primal constraint violation.",
  OptimalityTol: "Allowed dual optimality violation.",
  NumericFocus: "Extra effort spent detecting and handling numerical issues.",
  ScaleFlag: "Controls automatic scaling of coefficients.",
  AggFill: "Limits fill introduced by presolve aggregation.",
  TimeLimit: "Maximum optimization time in seconds.",
  OutputFlag: "Enables solver output.",
  LogToConsole: "Prints solver messages to the run console.",
  LogFile: "File receiving the complete solver log.",
};
function regionColor(asset) { const match = String(asset).match(/CL(\d+)/); return match ? palette[(Number(match[1]) - 1) % palette.length] : "#087f78"; }
function carrierKey(value) { return String(value).toLowerCase().replaceAll(" ", "-"); }
function carrierColor(value) { return ({ Electricity: "#e3ad2f", "Natural gas": "#d75d42", Hydrogen: "#087f78", CO2: "#286a9b" })[value] || "#66757b"; }
function flattenCoordinates(value) { return typeof value[0] === "number" ? [value] : value.flatMap(flattenCoordinates); }
function formatDate(epoch) { return epoch ? new Date(Number(epoch) * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric" }) : ""; }
function escapeHtml(value) { const node = document.createElement("span"); node.textContent = value == null ? "" : String(value); return node.innerHTML; }

document.querySelectorAll("[data-view]").forEach((button) => button.addEventListener("click", async () => {
  if (button.dataset.view !== "network" && state.network3dCleanup) { state.network3dCleanup(); state.network3dCleanup = null; }
  document.querySelectorAll("[data-view]").forEach((item) => item.classList.toggle("active", item === button));
  document.querySelectorAll(".view").forEach((view) => view.classList.toggle("active", view.id === `view-${button.dataset.view}`));
  window.dispatchEvent(new Event("resize"));
  if (button.dataset.view === "dispatch") loadDispatch();
  if (button.dataset.view === "flexibility") { await loadFlexibilityOptions(); loadFlexibility(); }
  if (button.dataset.view === "network") loadNetwork();
  if (button.dataset.view === "balance") { await loadActivityOptions(); loadActivityBalance(); }
  if (button.dataset.view === "emissions") loadEmissions();
  if (button.dataset.view === "stats") loadSolverStats();
}));
document.querySelectorAll("[data-review-view]").forEach((button) => button.addEventListener("click", () => {
  showReviewSection(button.dataset.reviewView);
  loadReviewSection(button.dataset.reviewView);
}));
const focusStoichiometryAsset = (event) => {
  const target = event.target.closest("[data-review-asset]");
  if (!target) return;
  event.stopPropagation();
  loadReviewStoichiometryAsset(target.dataset.reviewAsset);
};
["stoichiometryDiagram", "stoichiometryTable"].forEach((id) => {
  $(id).addEventListener("click", focusStoichiometryAsset);
  $(id).addEventListener("keydown", (event) => {
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    focusStoichiometryAsset(event);
  });
});
document.addEventListener("click", (event) => {
  const target = event.target.closest("[data-review-asset]");
  if (target) reviewFocusAsset(target.dataset.reviewAsset);
});
document.querySelectorAll(".section-button").forEach((button) => button.addEventListener("click", () => showWorkspace(button.dataset.workspace)));
document.querySelectorAll(".primary-tab").forEach((button) => button.addEventListener("click", () => showWorkspace(button.dataset.workspace, button.dataset.panel)));
$("runSearch").addEventListener("input", debounce(renderRunList));
delegate("runList", "[data-run]", "click", (button) => selectRun(button.dataset.run));
delegate("runList", "[data-delete-run]", "click", (button) => deleteRun(button.dataset.deleteRun));
delegate("reviewScenarioList", "[data-review-dataset]", "click", (button) => {
  if ($("reviewDataset").value === button.dataset.reviewDataset) return;
  $("reviewDataset").value = button.dataset.reviewDataset;
  renderReviewScenarioList();
  loadReviewSection("summary", true);
});
$("networkPlay").addEventListener("click", toggleNetworkAnimation);
$("flexTechnology").addEventListener("change", () => { $("flexFamily").textContent = $("flexTechnology").selectedOptions[0]?.dataset.family || "Flexibility"; updateFlexibilityControls(); loadFlexibility(); });
$("flexSearch").addEventListener("input", debounce(() => {
  const previous = $("flexTechnology").value;
  if (renderFlexibilityOptions() !== previous) loadFlexibility();
}, 200));
$("flexNode").addEventListener("change", loadFlexibility);
$("flexYear").addEventListener("change", loadFlexibility);
$("flexWindowDays").addEventListener("change", loadFlexibility);
$("hubSelect").addEventListener("change", loadDispatch);
$("dispatchYear").addEventListener("change", loadDispatch);
$("repPeriod").addEventListener("change", loadDispatch);
$("networkYear").addEventListener("change", loadNetwork);
$("commoditySelect").addEventListener("change", loadNetwork);
$("networkMapMode").addEventListener("change", loadNetwork);
$("networkMunicipalities").addEventListener("change", loadNetwork);
function updateNetwork3dControls() {
  const threeDimensional = $("networkDimension").value === "3d", vres = $("network3dBars").value !== "demand";
  $("networkMapMode").disabled = false; $("networkPlay").disabled = false; $("network3dBarsField").hidden = !threeDimensional;
  $("networkDemandLegendItem").hidden = !threeDimensional || vres;
  $("networkSolarLegendItem").hidden = !threeDimensional || !vres;
  $("networkOnshoreLegendItem").hidden = !threeDimensional || !vres;
  $("networkOffshoreLegendItem").hidden = !threeDimensional || !vres;
}
$("networkDimension").addEventListener("change", () => { if ($("networkDimension").value === "3d" && $("networkMapMode").value === "conceptual") $("networkMapMode").value = "light"; updateNetwork3dControls(); loadNetwork(); });
$("network3dBars").addEventListener("change", () => { updateNetwork3dControls(); loadNetwork(); });
$("balanceActivity").addEventListener("change", loadActivityBalance);
$("emissionsGroup").addEventListener("change", loadEmissions);
$("emissionsYear").addEventListener("change", loadEmissions);
$("solverLogButton").addEventListener("click", toggleSolverLog);
$("reviewAsset").addEventListener("change", loadAssetGraph);
$("downloadAssetGraph").addEventListener("click", () => downloadPlotData({ id: "assetGraph" }));
$("reviewDataset").addEventListener("change", () => { renderReviewScenarioList(); loadReviewSection("summary", true); });
$("reviewTechnologySearch").addEventListener("input", debounce(renderReviewTechnologyCosts));
$("reviewTechnologySector").addEventListener("change", renderReviewTechnologyCosts);
$("reviewStoichiometryTechnology").addEventListener("change", () => { state.reviewStoichiometryAsset = ""; loadReviewStoichiometry(); });
$("reviewStoichiometryBack").addEventListener("click", () => { state.reviewStoichiometryAsset = ""; loadReviewStoichiometry(); });
$("reviewRegion").addEventListener("change", () => loadReviewRegional());
async function setShowIds(enabled) {
  state.showIds = enabled;
  $("showIdsToggle").checked = enabled;
  $("reviewShowIdsToggle").checked = enabled;
  if (state.panel === "scenario-review" && activeReviewSection() === "stoichiometry") {
    if (state.reviewStoichiometryAsset) await loadReviewStoichiometryAsset(state.reviewStoichiometryAsset);
    else await loadReviewStoichiometry();
  }
  if (state.panel === "scenario-review" && activeReviewSection() === "regional") await loadReviewRegional();
  state.reviewSystemMap?.setShowIds(enabled);
  await refreshVisibleResultView();
}
$("showIdsToggle").addEventListener("change", () => setShowIds($("showIdsToggle").checked));
$("reviewShowIdsToggle").addEventListener("change", () => setShowIds($("reviewShowIdsToggle").checked));
$("runModelButton").addEventListener("click", startRun);
$("cancelRunButton").addEventListener("click", cancelRun);
$("openRunResultsButton").addEventListener("click", openActiveJobResults);
$("runCampaignButton").addEventListener("click", startCampaign);
$("cancelCampaignButton").addEventListener("click", cancelCampaign);
$("pauseCampaignButton").addEventListener("click", () => setCampaignState("pause"));
$("resumeCampaignButton").addEventListener("click", () => setCampaignState("resume"));
$("addParameterRow").addEventListener("click", addParameterRow);
$("duplicateParameterRows").addEventListener("click", duplicateParameterRows);
$("removeParameterRows").addEventListener("click", removeParameterRows);
$("saveParameterSpace").addEventListener("click", saveParameterSpace);
$("loadParameterSpace").addEventListener("click", () => $("loadParameterSpaceFile").click());
$("loadParameterSpaceFile").addEventListener("change", (event) => event.target.files[0] && loadParameterSpaceFile(event.target.files[0]));
$("validateScenario").addEventListener("click", () => validateScenario(true));
$("previewScenario").addEventListener("click", previewScenario);
$("campaignParameter").addEventListener("change", () => renderSelectedCampaignParameter((state.activeCampaign?.variants || []).filter((variant) => variant.status === "completed" && variant.objective != null)));
$("sensitivityIndex").addEventListener("change", renderSensitivity);
$("refreshSensitivity").addEventListener("click", () => loadCampaignSensitivity().catch((error) => toast(error.message)));
for (const id of ["scenarioSamplingMethod", "scenarioVariants", "scenarioWorkers"]) {
  $(id).addEventListener("change", updateSamplingDesign);
  $(id).addEventListener("input", updateSamplingDesign);
}
$("scenarioDataset").addEventListener("change", () => loadScenarioCatalog($("scenarioDataset").value));
$("datasetSelect").addEventListener("change", updateDatasetDetails);
$("yearChoices").addEventListener("change", (event) => {
  const dataset = state.options?.datasets?.find((item) => item.id === $("datasetSelect").value);
  if (dataset?.singleYearOnly && event.target.checked) {
    $("yearChoices").querySelectorAll("input").forEach((year) => { year.checked = year === event.target; });
  }
  if (selectedTemporalMode() === "clustered" && selectedSolveYears().length > 1) document.querySelector('input[name="temporalMode"][value="input"]').checked = true;
  updateTemporalControls();
});
document.querySelectorAll('input[name="temporalMode"]').forEach((input) => input.addEventListener("change", () => {
  if (input.checked && input.value === "clustered") {
    const selected = [...$("yearChoices").querySelectorAll('input:checked')];
    selected.slice(1).forEach((year) => { year.checked = false; });
  }
  updateTemporalControls();
}));
$("selectAllYears").addEventListener("click", () => {
  $("yearChoices").querySelectorAll("input").forEach((year) => { year.checked = true; });
  if (selectedSolveYears().length > 1) document.querySelector('input[name="temporalMode"][value="input"]').checked = true;
  updateTemporalControls();
});
$("clearYears").addEventListener("click", () => {
  $("yearChoices").querySelectorAll("input").forEach((year) => { year.checked = false; });
  updateTemporalControls();
});
$("solverSelect").addEventListener("change", () => {
  const solver = state.options.solvers.find((item) => item.id === $("solverSelect").value);
  fillSolverMethods("solveMethod", solver?.methods || []);
  updateSolverDetails();
  updateSetupSummary();
});
$("addDatasetButton").addEventListener("click", addDatasetFolder);
$("removeDatasetButton").addEventListener("click", removeDatasetFolder);
$("openDatasetButton").addEventListener("click", () => openFolder({ dataset: $("datasetSelect").value }));
$("changeRunsDirButton").addEventListener("click", changeRunsDir);
$("openRunsDirButton").addEventListener("click", () => openFolder());
$("solveMethod").addEventListener("change", updateSetupSummary);
$("scenarioSolver").addEventListener("change", () => {
  const solver = state.options.solvers.find((item) => item.id === $("scenarioSolver").value);
  fillSolverMethods("scenarioSolveMethod", solver?.methods || []);
});
$("representativePeriods").addEventListener("input", () => { $("representativePeriodsNumber").value = $("representativePeriods").value; });
$("representativePeriodsNumber").addEventListener("input", () => { $("representativePeriods").value = Math.min(60, Number($("representativePeriodsNumber").value)); });
$("threads").addEventListener("input", () => { $("threadsNumber").value = $("threads").value; });
$("threadsNumber").addEventListener("input", () => { $("threads").value = $("threadsNumber").value; });
renderIcons();
window.addEventListener("load", renderIcons, { once: true });
if (location.protocol === "file:") {
  document.body.classList.add("file-mode");
  $("fileLaunchNotice").hidden = false;
} else {
  Promise.all([loadOptions(), loadRuns()]).catch((error) => toast(error.message));
}

function applyResultMetadata(metadata) {
  state.metadata = metadata;
  state.technologyNames = new Map((state.metadata.technologies || []).flatMap((item) => [[item.asset, item.name || item.id], [item.id, item.name || item.id]]));
  state.activityNames = new Map((state.metadata.activities || []).map((item) => [item.asset, item.name]));
  state.technologyUnits = new Map((state.metadata.technologies || []).map((item) => [item.asset, modelUnit(item.units)]));
  state.activityUnits = new Map((state.metadata.activities || []).map((item) => [item.asset, modelUnit(item.units)]));
}

async function refreshVisibleResultView() {
  if (!state.selectedRun) return;
  renderOverview();
  populateControls();
  const active = document.querySelector(".view.active")?.id;
  if (active === "view-dispatch") await loadDispatch();
  if (active === "view-flexibility") { await loadFlexibilityOptions(); await loadFlexibility(); }
  if (active === "view-balance") { await loadActivityOptions(); await loadActivityBalance(); }
}

async function loadActivityOptions() {
  if (!state.selectedRun) return;
  const payload = await resultQuery("/api/activity-balance", { run: state.selectedRun });
  const activities = payload.activities?.length ? payload.activities : (state.overview?.hubs || []).map((asset) => ({ asset, name: cleanName(asset), units: inferredActivityUnit(asset) }));
  const preferred = activities.find((item) => /electricity/i.test(item.name)) || activities[0];
  $("balanceActivity").innerHTML = activities.map((item) => `<option value="${escapeHtml(item.asset)}" data-unit="${escapeHtml(item.units || "")}">${escapeHtml(cleanName(item.asset))}</option>`).join("");
  if (preferred) $("balanceActivity").value = preferred.asset;
}

async function loadActivityBalance() {
  if (!state.selectedRun || !$("balanceActivity").value) return;
  showVisualizationLoading("balanceChart", "Loading activity balance");
  const payload = await resultQuery("/api/activity-balance", { run: state.selectedRun, activity: $("balanceActivity").value });
  const rows = payload.rows || [];
  $("balanceTitle").textContent = cleanName(payload.selected);
  const unit = annualUnit(payload.selected);
  $("balanceUnit").textContent = unit;
  $("balanceChartUnit").textContent = unit;
  $("balanceChart").className = "chart wide";
  $("balanceChart").textContent = "";
  const years = [...new Set(rows.map((row) => Number(row.milestone_year)))].sort((a, b) => a - b);
  const grouped = new Map();
  rows.forEach((row) => {
    const key = `${row.direction}|||${row.counterparty}`;
    if (!grouped.has(key)) grouped.set(key, { direction: row.direction, counterparty: row.counterparty, values: new Map(), total: 0 });
    const group = grouped.get(key), value = Number(row.value);
    group.values.set(Number(row.milestone_year), (group.values.get(Number(row.milestone_year)) || 0) + value);
    group.total += Math.abs(value);
  });
  const ranked = [...grouped.values()].sort((left, right) => right.total - left.total);
  const visible = ranked.slice(0, 16), remainder = ranked.slice(16);
  for (const direction of ["in", "out"]) {
    const omitted = remainder.filter((group) => group.direction === direction);
    if (!omitted.length) continue;
    visible.push({ direction, counterparty: direction === "in" ? "Other incoming" : "Other outgoing", values: new Map(years.map((year) => [year, omitted.reduce((sum, group) => sum + (group.values.get(year) || 0), 0)])) });
  }
  const incomingColors = ["#087f78", "#16856c", "#3b9b81", "#69ad85", "#286a9b", "#4f7cac", "#77966d", "#70a7a0"];
  const outgoingColors = ["#d75d42", "#ff8617", "#c9822d", "#b85b3c", "#e3ad2f", "#a85b47", "#c7774d", "#d99a55"];
  let incomingIndex = 0, outgoingIndex = 0;
  const traces = visible.map((group) => {
    const incoming = group.direction === "in";
    const color = incoming ? incomingColors[incomingIndex++ % incomingColors.length] : outgoingColors[outgoingIndex++ % outgoingColors.length];
    return {
      type: "bar", name: `${incoming ? "In" : "Out"} · ${cleanName(group.counterparty)}`,
      x: years, y: years.map((year) => (incoming ? 1 : -1) * (group.values.get(year) || 0)),
      marker: { color }, customdata: years.map(() => cleanName(group.counterparty)),
      hovertemplate: `%{customdata}<br>${incoming ? "Incoming" : "Outgoing"}: <b>%{y:,.2f} ${escapeHtml(unit)}</b><extra></extra>`,
    };
  });
  registerPlotDownload("balanceChart", rows, [["direction", "Direction"], ["counterparty", "Counterparty"], ["milestone_year", "Year"], ["value", `Annual flow (${unit})`]], `${state.selectedRun}-activity-balance-${payload.selected}.csv`);
  drawPlot("balanceChart", traces, { ...plotLayout, barmode: "relative", margin: { l: 78, r: 330, t: 15, b: 58 }, xaxis: { title: "Milestone year", type: "category", gridcolor: "#e5ebe8" }, yaxis: { title: `Annual flow (${unit})`, zerolinecolor: "#17252b", zerolinewidth: 1.4, gridcolor: "#e5ebe8" }, legend: { orientation: "v", x: 1.02, xanchor: "left", y: 1, yanchor: "top", font: { size: 10 }, itemsizing: "constant" } }, plotConfig);
}

async function loadEmissions() {
  if (!state.selectedRun) return;
  showVisualizationLoading("emissionsChart", "Loading emissions");
  const payload = await resultQuery("/api/emissions", { run: state.selectedRun, groupBy: $("emissionsGroup").value, year: $("emissionsYear").value });
  if (!payload.available) {
    $("emissionsChart").className = "chart wide empty"; $("emissionsChart").textContent = "This scenario has no identifiable CO2 target or storage flows."; $("emissionsInfographic").className = "carbon-infographic empty"; $("emissionsInfographic").textContent = "No carbon-flow data available"; $("emissionTotals").innerHTML = ""; $("emissionsUnit").textContent = "annual CO2"; return;
  }
  const totals = payload.totals;
  const unit = payload.unit || "units/year";
  $("emissionsUnit").textContent = unit;
  $("emissionsFlowYear").textContent = `${payload.summaryYear} · ${unit}`;
  const carbonStage = (icon, label, value, detail, cls) => `<div class="carbon-stage ${cls}"><i data-lucide="${icon}" aria-hidden="true"></i><span>${escapeHtml(label)}</span><strong>${formatNumber(value, 2)}</strong><small>${escapeHtml(detail)}</small></div>`;
  $("emissionsInfographic").className = "carbon-infographic";
  $("emissionsInfographic").innerHTML = `<div class="carbon-air-path">${carbonStage("factory", "Gross emitted", totals.toAir, unit, "gross")}<span class="carbon-operator">−</span>${carbonStage("wind", "Removed from air", totals.airRemoval, unit, "removed")}<span class="carbon-operator">=</span>${carbonStage("cloud", "Total net emitted", totals.netToAir, unit, "net")}</div><div class="carbon-capture-path">${carbonStage("scan-line", "Captured through CCUS", totals.captured || 0, unit, "captured")}<span class="carbon-split"><i data-lucide="git-branch" aria-hidden="true"></i></span><div class="carbon-destinations">${carbonStage("refresh-cw", "Utilized", totals.utilized || 0, unit, "utilized")}${carbonStage("archive", "Permanently stored", totals.stored, unit, "stored")}</div></div>`;
  renderIcons();
  const summaryCards = [
    ["To air", totals.toAir, "emitted", "Gross annual CO2 flow into the air-target account before removals."],
    ["Air removal", totals.airRemoval, "stored", "Annual CO2 flow out of the air-target account into removal technologies."],
    ["Net to air", totals.netToAir, "net", "To air minus air removal. This is the value tested against the annual target."],
    ["Permanent storage", totals.stored, "stored", "Annual CO2 sent to permanent storage. It is reported separately and is not subtracted again from net-to-air."],
  ];
  if (payload.target) summaryCards.push([`Target ${payload.target.sense}`, payload.target.value, "net", "Annual net-to-air constraint from the input dataset."]);
  $("emissionTotals").innerHTML = summaryCards.map(([label, value, cls, title]) => `<span class="emission-total ${cls}" title="${escapeHtml(title)}"><small>${escapeHtml(label)} · ${payload.summaryYear}</small><strong>${formatNumber(value, 2)}</strong><small>${escapeHtml(unit)}</small></span>`).join("");
  const years = [...new Set(payload.rows.map((row) => Number(row.period)))].sort((a, b) => a - b);
  const grouped = new Map();
  payload.rows.filter((row) => row.category !== "Stored").forEach((row) => {
    const key = `${row.category}|||${row.group}`;
    if (!grouped.has(key)) grouped.set(key, { category: row.category, group: row.group, values: new Map(), total: 0 });
    const item = grouped.get(key), value = Number(row.value);
    item.values.set(Number(row.period), (item.values.get(Number(row.period)) || 0) + value);
    item.total += Math.abs(value);
  });
  const ranked = [...grouped.values()].sort((left, right) => right.total - left.total);
  const visible = ranked.slice(0, 16), remainder = ranked.slice(16);
  for (const category of ["To air", "Air removal"]) {
    const omitted = remainder.filter((item) => item.category === category);
    if (!omitted.length) continue;
    visible.push({ category, group: `Other ${category.toLowerCase()}`, values: new Map(years.map((year) => [year, omitted.reduce((sum, item) => sum + (item.values.get(year) || 0), 0)])) });
  }
  const toAirColors = ["#d75d42", "#ff8617", "#c9822d", "#b85b3c", "#e3ad2f", "#a85b47", "#c7774d", "#d99a55"];
  const removalColors = ["#087f78", "#16856c", "#3b9b81", "#69ad85", "#286a9b", "#4f7cac", "#77966d", "#70a7a0"];
  let toAirIndex = 0, removalIndex = 0;
  const traces = visible.map((item) => {
    const toAir = item.category === "To air";
    const color = toAir ? toAirColors[toAirIndex++ % toAirColors.length] : removalColors[removalIndex++ % removalColors.length];
    return {
      type: "bar", name: `${item.category} · ${item.group}`,
      x: years, y: years.map((year) => (toAir ? 1 : -1) * (item.values.get(year) || 0)),
      marker: { color }, customdata: years.map(() => item.group),
      hovertemplate: `%{customdata}<br>${item.category}: <b>%{y:,.2f} ${escapeHtml(unit)}</b><extra></extra>`,
    };
  });
  registerPlotDownload("emissionsChart", payload.rows, [["period", "Year"], ["group", "Group"], ["category", "Category"], ["value", `CO2 (${unit})`]], `${state.selectedRun}-emissions-${$("emissionsGroup").value}.csv`);
  $("emissionsChart").className = "chart wide"; $("emissionsChart").textContent = "";
  drawPlot("emissionsChart", traces, { ...plotLayout, barmode: "relative", margin: { l: 82, r: 330, t: 15, b: 58 }, xaxis: { title: "Milestone year", type: "category", gridcolor: "#e5ebe8" }, yaxis: { title: `Annual CO2 (${unit})`, zerolinecolor: "#17252b", zerolinewidth: 1.4, gridcolor: "#e5ebe8" }, legend: { orientation: "v", x: 1.02, xanchor: "left", y: 1, yanchor: "top", font: { size: 10 }, itemsizing: "constant" } }, plotConfig);
}

async function loadSolverStats() {
  if (!state.selectedRun) return;
  showVisualizationLoading("solverTimingChart", "Loading solver statistics");
  const payload = await resultQuery("/api/solver-stats", { run: state.selectedRun });
  const matrixItems = [
    ["Rows before presolve", payload.matrix.original.rows], ["Columns before presolve", payload.matrix.original.columns], ["Nonzeros before presolve", payload.matrix.original.nonzeros],
    ["Rows after presolve", payload.matrix.presolved.rows], ["Columns after presolve", payload.matrix.presolved.columns], ["Nonzeros after presolve", payload.matrix.presolved.nonzeros],
  ];
  $("solverMatrixGrid").innerHTML = matrixItems.map(([label, value]) => `<article class="metric"><span>${label}</span><strong>${value == null ? "-" : formatNumber(value, 0)}</strong><small>${value == null ? "not recorded" : "matrix size"}</small></article>`).join("");
  const phases = [
    ["Input loading", payload.timing.load], ["Clustering", payload.timing.clustering], ["Problem building", payload.timing.problemBuild],
    ["Presolve", payload.timing.presolve], ["Barrier", payload.timing.barrier], ["Crossover", payload.timing.crossover],
    ["Other solver work", payload.timing.solverOther], ["Post-processing", payload.timing.postProcessing], ["Data writing", payload.timing.dataWriting],
  ];
  const available = phases.filter(([, value]) => value != null);
  $("solverTimingTotal").textContent = payload.timing.total == null ? "Total unavailable" : `${formatNumber(payload.timing.total, 2)} seconds total`;
  $("solverTimingChart").className = "chart wide"; $("solverTimingChart").textContent = "";
  drawPlot("solverTimingChart", [{ type: "bar", orientation: "h", y: available.map(([label]) => label).reverse(), x: available.map(([, value]) => value).reverse(), marker: { color: available.map((_, index) => palette[index % palette.length]).reverse() }, hovertemplate: "%{y}<br><b>%{x:,.3f} s</b><extra></extra>" }], { ...plotLayout, margin: { l: 145, r: 20, t: 12, b: 48 }, xaxis: { title: "Elapsed seconds", gridcolor: "#e5ebe8" }, yaxis: { automargin: true } }, plotConfig);
  const missing = phases.filter(([, value]) => value == null).map(([label]) => label);
  $("solverTimingNote").textContent = `${missing.length ? `Not separately recorded: ${missing.join(", ")}. ` : ""}Data writing is Tulipa's solution extraction and DuckDB update phase; solver overhead is solve time not attributed to logged presolve, barrier, or crossover.`;
  renderTable("solverSettingsTable", (payload.settings || []).map((row) => ({ ...row, meaning: solverSettingDescriptions[row.attribute] || "Solver-specific option." })), [["attribute", "Setting"], ["value", "Value"], ["meaning", "Meaning"]]);
  const solverName = ({ gurobi: "Gurobi", highs: "HiGHS", cplex: "CPLEX", xpress: "Xpress" })[String(payload.solver).toLowerCase()] || payload.solver || "-";
  $("solverStatsFacts").innerHTML = [["Solver", solverName], ["Barrier iterations", payload.barrierIterations], ["Barrier work units", payload.barrierWorkUnits], ["Solver time", payload.timing.solve], ["Status", payload.statusLine || "-"]].map(([label, value]) => `<div><dt>${label}</dt><dd>${typeof value === "number" ? formatNumber(value, 3) : escapeHtml(value ?? "-")}</dd></div>`).join("");
  $("solverLogButton").disabled = !payload.logAvailable;
  $("solverLogHint").textContent = payload.logAvailable ? "The complete log is loaded only when requested." : "No persisted solver log is available for this run.";
  $("solverLog").hidden = true; $("solverLog").textContent = "";
  $("solverLogButton").innerHTML = '<i data-lucide="terminal"></i>Show solver log'; renderIcons();
}

async function toggleSolverLog() {
  if (!$("solverLog").hidden) {
    $("solverLog").hidden = true; $("solverLogButton").innerHTML = '<i data-lucide="terminal"></i>Show solver log'; renderIcons(); return;
  }
  const payload = await query("/api/solver-stats", { run: state.selectedRun, includeLog: true });
  $("solverLog").textContent = payload.log || "No solver log is available."; $("solverLog").hidden = false;
  $("solverLogButton").innerHTML = '<i data-lucide="eye-off"></i>Hide solver log'; renderIcons();
}

function activeReviewSection() { return document.querySelector("[data-review-view].active")?.dataset.reviewView || "summary"; }
function reviewName(asset) { return state.reviewNames?.get(asset) || cleanName(asset); }

function showReviewSection(section) {
  document.querySelectorAll("[data-review-view]").forEach((button) => button.classList.toggle("active", button.dataset.reviewView === section));
  document.querySelectorAll(".review-view").forEach((view) => view.classList.toggle("active", view.id === `review-view-${section}`));
  window.dispatchEvent(new Event("resize"));
}

/** Follow an asset reference from any review table or diagram to the view that explains it. */
async function reviewFocusAsset(assetId) {
  if (!assetId) return;
  try {
    if (activeReviewSection() === "stoichiometry") {
      await loadReviewStoichiometryAsset(assetId);
      return;
    }
    const technology = state.reviewStoichiometryAssets?.get(assetId);
    if (technology && technology !== $("reviewStoichiometryTechnology").value) {
      showReviewSection("stoichiometry");
      $("reviewStoichiometryTechnology").value = technology;
      await loadReviewStoichiometry();
      return;
    }
    showReviewSection("summary");
    const listed = () => [...$("reviewAsset").options].some((option) => option.value === assetId);
    if (!listed()) await loadScenarioReview();
    if (!listed()) { toast(`${reviewName(assetId)} has no topology in this input database`); return; }
    $("reviewAsset").value = assetId;
    await loadAssetGraph();
    $("assetGraph").scrollLeft = 0;
    $("assetGraph").closest(".panel")?.scrollIntoView({ behavior: "smooth", block: "start" });
  } catch (error) { toast(error.message); }
}

async function loadReviewSection(section = activeReviewSection(), reset = false) {
  if (!$("reviewDataset")?.value) return;
  if (reset) {
    state.reviewSystemMap?.destroy(); state.reviewSystemMap = null;
    state.reviewNames = new Map(); state.reviewTechnologyRows = []; state.reviewStoichiometryAssets = new Map();
    $("reviewTechnologySearch").value = ""; $("reviewStoichiometryTechnology").innerHTML = ""; $("reviewRegion").innerHTML = "";
    showReviewSection(section);
  }
  try {
    if (section === "summary") await loadScenarioReview();
    if (section === "system-map") {
      state.reviewSystemMap ||= window.ScenarioSystemMap.create($("systemMapCanvas"), {
        load: (dataset) => query("/api/input-review", { dataset, section: "system-map" }),
        currentDataset: () => $("reviewDataset").value,
      });
      await state.reviewSystemMap.load($("reviewDataset").value, state.showIds);
    }
    if (section === "technologies") await loadReviewTechnologies();
    if (section === "stoichiometry") await loadReviewStoichiometry();
    if (section === "policies") await loadReviewPolicies();
    if (section === "regional") await loadReviewRegional();
  } catch (error) { toast(error.message); }
}

async function loadScenarioReview() {
  const dataset = $("reviewDataset").value;
  showVisualizationLoading("assetTypeChart", "Loading asset types");
  showVisualizationLoading("sectorChart", "Loading sectors");
  showVisualizationLoading("carrierChart", "Loading carriers");
  const payload = await query("/api/input-review", { dataset, section: "summary" });
  const summary = payload.summary || {};
  $("reviewScope").textContent = `${(summary.years || []).join(", ") || "Static"} · ${formatNumber(summary.technologies, 0)} technologies`;
  $("reviewMetrics").innerHTML = [["Assets", formatNumber(summary.assets, 0)], ["Flows", formatNumber(summary.flows, 0)], ["Technologies", formatNumber(summary.technologies, 0)], ["Activity hubs", formatNumber(summary.activities, 0)], ["Milestone years", (summary.years || []).join(", ") || "Static"], ["Energy carriers", formatNumber((payload.carriers || []).length, 0)]].map(([label, value]) => `<article class="metric"><span>${label}</span><strong>${escapeHtml(value)}</strong></article>`).join("");
  const donut = (id, rows, colors, filename) => {
    registerPlotDownload(id, rows, [["group", "Group"], ["value", "Count"]], filename);
    $(id).className = "chart"; $(id).textContent = "";
    return drawPlot(id, [{ type: "pie", labels: rows.map((row) => row.group), values: rows.map((row) => row.value), hole: .52, marker: { colors } }], { ...plotLayout, margin: { l: 10, r: 10, t: 10, b: 10 }, showlegend: true, legend: { orientation: "h" } }, plotConfig);
  };
  donut("assetTypeChart", payload.assetsByType || [], palette, `${dataset}-assets-by-type.csv`);
  donut("sectorChart", (payload.sectors || []).slice(0, 12), palette.slice().reverse(), `${dataset}-technologies-by-sector.csv`);
  donut("carrierChart", (payload.carriers || []).slice(0, 12), palette, `${dataset}-flows-by-carrier.csv`);
  state.reviewNames = new Map((payload.assets || []).map((item) => [item.asset, item.name || item.id]));
  const previous = $("reviewAsset").value;
  $("reviewAsset").innerHTML = (payload.assets || []).map((item) => `<option value="${escapeHtml(item.asset)}">${escapeHtml(item.name || item.id)}</option>`).join("");
  if ([...$("reviewAsset").options].some((option) => option.value === previous)) $("reviewAsset").value = previous;
  await loadAssetGraph();
}

async function loadReviewTechnologies() {
  ["technologyCapexChart", "technologyFomChart", "technologyVomChart"].forEach((id) => showVisualizationLoading(id, "Loading technology costs"));
  const payload = await query("/api/input-review", { dataset: $("reviewDataset").value, section: "technologies" });
  state.reviewTechnologyRows = payload.rows || [];
  const previousSector = $("reviewTechnologySector").value;
  const sectors = [...new Set(state.reviewTechnologyRows.map(technologySector).filter(Boolean))].sort();
  $("reviewTechnologySector").innerHTML = `<option value="">All sectors</option>${sectors.map((sector) => `<option value="${escapeHtml(sector)}">${escapeHtml(sector)}</option>`).join("")}`;
  if (sectors.includes(previousSector)) $("reviewTechnologySector").value = previousSector;
  renderReviewTechnologyCosts();
}

function modelCostUnit(value, fallback) {
  const unit = String(value || "").trim().replace(/^\[|\]$/g, "");
  if (!unit || unit.toLowerCase() === "missing") return fallback;
  return unit.includes("/") ? `(${unit})` : unit;
}

function technologyCostUnit(row, field) {
  if (field === "variable_cost") return `M€/${modelCostUnit(row.activity_unit, "UoA")}`;
  const capacityUnit = modelCostUnit(row.capacity_unit, "UoC");
  return field === "fixed_cost" ? `M€/${capacityUnit}/year` : `M€/${capacityUnit}`;
}

function technologySector(row) {
  return String(row.sector || "Other").replace(/\s+(?:CL|NS)\d+$/i, "").trim();
}

function uniqueTechnologyAssumptions(rows) {
  const unique = new Map();
  rows.forEach((row) => {
    const sectorGroup = technologySector(row);
    const key = [row.name, sectorGroup, row.subsector, row.year, row.investment_cost, row.fixed_cost, row.variable_cost, row.capacity_unit, row.activity_unit].join("|");
    if (!unique.has(key)) unique.set(key, { ...row, sector_group: sectorGroup });
  });
  return [...unique.values()];
}

function renderTechnologyCostChart(id, rows, field, label, sectorColors) {
  const ranked = rows.filter((row) => Number(row[field])).sort((a, b) => Math.abs(Number(b[field])) - Math.abs(Number(a[field]))).slice(0, 18).reverse();
  registerPlotDownload(id, rows, [["technology", "Technology"], ["name", "Name"], ["sector_group", "Sector"], ["subsector", "Subsector"], ["year", "Commission year"], [field, label], [`${field}_unit`, `${label} unit`]], `${$("reviewDataset").value}-${field.replaceAll("_", "-")}.csv`);
  if (!ranked.length) { $(id).className = "chart empty"; $(id).textContent = `No non-zero ${label} assumptions`; return; }
  $(id).className = "chart"; $(id).textContent = "";
  const axisUnit = { investment_cost: "M€/UoC", fixed_cost: "M€/UoC-year", variable_cost: "M€/UoA" }[field];
  drawPlot(id, [{ type: "bar", orientation: "h", y: ranked.map((row) => row.name), x: ranked.map((row) => row[field]), marker: { color: ranked.map((row) => sectorColors.get(row.sector_group) || "#7b8985") }, customdata: ranked.map((row) => [row.sector_group, technologyCostUnit(row, field)]), hovertemplate: "%{y}<br>%{customdata[0]}<br><b>%{x:,.3f} %{customdata[1]}</b><extra></extra>" }], { ...plotLayout, margin: { l: 145, r: 12, t: 8, b: 54 }, xaxis: { title: axisUnit, gridcolor: "#e5ebe8", zerolinecolor: "#aebdb8" }, yaxis: { automargin: true, tickfont: { size: 9 } }, showlegend: false }, plotConfig);
}

function renderReviewTechnologyCosts() {
  const term = $("reviewTechnologySearch").value.trim().toLowerCase();
  const selectedSector = $("reviewTechnologySector").value;
  const rows = uniqueTechnologyAssumptions(state.reviewTechnologyRows || []).filter((row) => (!selectedSector || row.sector_group === selectedSector) && (!term || `${row.technology} ${row.name} ${row.sector_group} ${row.subsector}`.toLowerCase().includes(term)));
  const unitRows = rows.map((row) => ({ ...row, investment_cost_unit: technologyCostUnit(row, "investment_cost"), fixed_cost_unit: technologyCostUnit(row, "fixed_cost"), variable_cost_unit: technologyCostUnit(row, "variable_cost") }));
  const visibleRows = ["investment_cost", "fixed_cost", "variable_cost"].flatMap((field) => unitRows.filter((row) => Number(row[field])).sort((a, b) => Math.abs(Number(b[field])) - Math.abs(Number(a[field]))).slice(0, 18));
  const sectorCounts = new Map();
  visibleRows.forEach((row) => sectorCounts.set(row.sector_group, (sectorCounts.get(row.sector_group) || 0) + 1));
  const visibleSectors = [...sectorCounts].sort((a, b) => b[1] - a[1]).map(([sector]) => sector);
  const sectorColors = new Map(visibleSectors.map((sector, index) => [sector, technologyCostPalette[index % technologyCostPalette.length]]));
  $("technologyCostLegend").innerHTML = visibleSectors.map((sector) => `<span><i style="background:${sectorColors.get(sector)}"></i>${escapeHtml(sector)}</span>`).join("");
  renderTechnologyCostChart("technologyCapexChart", unitRows, "investment_cost", "CAPEX", sectorColors);
  renderTechnologyCostChart("technologyFomChart", unitRows, "fixed_cost", "FOM", sectorColors);
  renderTechnologyCostChart("technologyVomChart", unitRows, "variable_cost", "VOM", sectorColors);
  const years = [...new Set(rows.map((row) => row.year))];
  const previewRows = (years.length > 1 ? years.flatMap((year) => unitRows.filter((row) => row.year === year).slice(0, 100)) : unitRows.slice(0, 250)).map((row) => ({ ...row, capex_display: `${formatNumber(row.investment_cost, 3)} ${row.investment_cost_unit}`, fom_display: `${formatNumber(row.fixed_cost, 3)} ${row.fixed_cost_unit}`, vom_display: `${formatNumber(row.variable_cost, 3)} ${row.variable_cost_unit}` }));
  renderTable("reviewTechnologyTable", previewRows, [["name", "Technology"], ["sector_group", "Sector"], ["subsector", "Subsector"], ["year", "Year"], ["capex_display", "CAPEX"], ["fom_display", "FOM"], ["vom_display", "VOM"]]);
}

async function loadReviewStoichiometry() {
  state.reviewStoichiometryAsset = "";
  const sequence = (state.reviewStoichiometrySequence || 0) + 1;
  state.reviewStoichiometrySequence = sequence;
  $("stoichiometryTitle").textContent = "Technology inputs and outputs";
  $("reviewStoichiometryBack").hidden = true;
  $("stoichiometryLegend").innerHTML = '<span class="input"><i></i>Input to technology</span><span class="output"><i></i>Output from technology</span><span class="subtle">Numbers beside a flow are its balance coefficient · select any box or linked table cell to open that asset</span>';
  const technology = $("reviewStoichiometryTechnology").value;
  showVisualizationLoading("stoichiometryDiagram", "Loading conversion structure");
  const payload = await query("/api/input-review", { dataset: $("reviewDataset").value, section: "stoichiometry", technology });
  if (sequence !== state.reviewStoichiometrySequence) return;
  if (!technology) {
    $("reviewStoichiometryTechnology").innerHTML = (payload.technologies || []).map((item) => `<option value="${escapeHtml(item.id)}">${escapeHtml(item.name || item.id)}</option>`).join("");
    $("reviewStoichiometryTechnology").value = payload.selected || "";
  }
  state.reviewStoichiometryAssets = new Map((payload.technologies || []).map((item) => [`tech__${item.id}`, item.id]));
  const rows = payload.rows || [], inputs = rows.filter((row) => Number(row.coefficient) < 0), outputs = rows.filter((row) => Number(row.coefficient) > 0);
  const counterparty = (row) => Number(row.coefficient) < 0 ? row.from_asset : row.to_asset;
  const displayRows = rows.map((row) => ({ ...row, direction: Number(row.coefficient) < 0 ? "Input" : "Output", activity_asset: counterparty(row), activity_display: state.showIds ? counterparty(row) : row.activity, from_display: state.showIds ? row.from_asset : row.from_name || reviewName(row.from_asset), to_display: state.showIds ? row.to_asset : row.to_name || reviewName(row.to_asset) }));
  const selected = (payload.technologies || []).find((item) => item.id === payload.selected) || {};
  const selectedName = selected.name || payload.selected;
  const focusAsset = rows.length ? (Number(rows[0].coefficient) < 0 ? rows[0].to_asset : rows[0].from_asset) : `tech__${payload.selected}`;
  renderStoichiometryGraph(payload, selected, selectedName, focusAsset, inputs, outputs, counterparty);
  const columns = [["direction", "Direction"], ["activity_display", "Activity", "activity_asset"], ["carrier", "Carrier"], ["coefficient", "Coefficient"], ["from_display", "From", "from_asset"], ["to_display", "To", "to_asset"], ["from_unit", "From unit"], ["to_unit", "To unit"], ["year", "Year"], ["investable", "Investable"], ["operational_cost", "Operational cost"], ["commodity_price", "Commodity price"], ["capacity", "Capacity"], ["capacity_coefficient", "Capacity coefficient"], ["conversion_coefficient", "Conversion coefficient"], ["producer_efficiency", "Producer efficiency"], ["flow_investment_cost", "Flow CAPEX"], ["flow_fixed_cost", "Flow FOM"], ["investment_limit", "Investment limit"], ["technical_lifetime", "Technical lifetime"], ["economic_lifetime", "Economic lifetime"], ["discount_rate", "Discount rate"]];
  renderTable("stoichiometryTable", displayRows, columns.map(([key, label, assetKey]) => [key, label, "literal", assetKey]), 4);
}

async function loadReviewStoichiometryAsset(assetId) {
  const sequence = (state.reviewStoichiometrySequence || 0) + 1;
  state.reviewStoichiometrySequence = sequence;
  state.reviewStoichiometryAsset = assetId;
  showVisualizationLoading("stoichiometryDiagram", "Loading component inputs and outputs");
  const payload = await query("/api/input-asset-graph", { dataset: $("reviewDataset").value, asset: assetId });
  if (sequence !== state.reviewStoichiometrySequence || state.reviewStoichiometryAsset !== assetId) return;
  const asset = payload.asset || assetId, info = payload.info || {}, links = payload.links || [];
  const name = info.name || reviewName(asset);
  const inbound = links.filter((link) => link.to_asset === asset), outbound = links.filter((link) => link.from_asset === asset);
  $("stoichiometryTitle").textContent = `Inputs and outputs: ${name}`;
  $("reviewStoichiometryBack").hidden = false;
  $("stoichiometryLegend").innerHTML = '<span class="input"><i></i>Input to component</span><span class="output"><i></i>Output from component</span><span class="subtle">Select any connected asset to inspect its inputs and outputs</span>';
  const carriers = [...new Set(links.map((link) => link.carrier).filter(Boolean))];
  renderDependencySummary("stoichiometrySummary", [
    ["Name", name], ["Kind", [info.entity_kind, info.tulipa_type].filter(Boolean).join(" · ")],
    ["Sector", info.sector], ["Subsector", info.subsector], ["Units", modelUnit(info.units, "-")],
    ["Connections", `${inbound.length} in · ${outbound.length} out`], ["Carriers", carriers.join(", ") || "None"],
  ]);
  const counterpart = (row, direction) => {
    const id = direction === "incoming" ? row.from_asset : row.to_asset;
    return { id, label: reviewName(id), title: reviewName(id), edgeTitle: `${direction === "incoming" ? "Into" : "Out of"} ${name} · ${row.carrier || "Flow"}${row.is_transport ? " · transport" : ""}` };
  };
  const host = $("stoichiometryDiagram");
  host.className = "asset-graph";
  host.innerHTML = dependencyGraphMarkup({
    focusLabel: name, focusId: asset,
    inbound: inbound.map((row) => counterpart(row, "incoming")),
    outbound: outbound.map((row) => counterpart(row, "outgoing")),
    ariaLabel: `Inputs and outputs for ${name}`,
    attribute: "data-review-asset",
  });
  renderTable("stoichiometryTable", links.map((row) => ({ ...row, direction: row.to_asset === asset ? "Input" : "Output" })), [
    ["direction", "Direction", "literal"], ["from_asset", "From", "literal"], ["to_asset", "To", "literal"],
    ["carrier", "Carrier", "literal"], ["is_transport", "Transport", "literal"],
  ]);
}

function renderStoichiometryGraph(payload, selected, selectedName, focusAsset, inputs, outputs, counterparty) {
  const host = $("stoichiometryDiagram"); host.className = "asset-graph";
  const carriers = [...new Set([...inputs, ...outputs].map((row) => row.carrier).filter(Boolean))];
  renderDependencySummary("stoichiometrySummary", [
    ["Technology", selectedName], ["Kind", [selected.process_type, selected.flexibility_type].filter((value) => value && value !== "none").join(" · ")],
    ["Sector", selected.sector], ["Subsector", selected.subsector], ["Capacity unit", modelUnit(selected.units, "-")],
    ["Flows", `${inputs.length} in · ${outputs.length} out`], ["Carriers", carriers.join(", ") || "None"],
  ]);
  const item = (row, direction) => {
    const asset = counterparty(row), unit = modelUnit(Number(row.coefficient) < 0 ? row.from_unit : row.to_unit, "");
    return {
      id: asset, label: state.showIds ? asset : row.activity || reviewName(asset),
      note: `${formatNumber(Math.abs(row.coefficient), 4)}${unit ? ` ${unit}` : ""}`,
      title: `${row.activity || reviewName(asset)} · ${row.carrier || "Flow"}`,
      edgeTitle: `${direction === "incoming" ? "Into" : "Out of"} ${selectedName} · ${row.carrier || "Flow"} · coefficient ${formatNumber(Math.abs(row.coefficient), 6)}`,
    };
  };
  host.innerHTML = dependencyGraphMarkup({
    focusLabel: state.showIds ? payload.selected : selectedName, focusId: focusAsset,
    inbound: inputs.map((row) => item(row, "incoming")),
    outbound: outputs.map((row) => item(row, "outgoing")),
    ariaLabel: `Inputs and outputs for ${selectedName}`,
    attribute: "data-review-asset",
  });
}

async function loadReviewPolicies() {
  const payload = await query("/api/input-review", { dataset: $("reviewDataset").value, section: "policies" });
  const counts = [["Annual targets", payload.annualTargets?.length], ["Resource ceilings", payload.resourceCeilings?.length], ["Investment groups", payload.investmentGroups?.length], ["Regional caps", payload.regionalCaps?.length]];
  $("reviewPolicyMetrics").innerHTML = counts.map(([label, value]) => `<article class="metric"><span>${label}</span><strong>${formatNumber(value, 0)}</strong></article>`).join("");
  renderTable("annualTargetsTable", payload.annualTargets || [], [["asset", "Asset"], ["year", "Year"], ["sense", "Sense"], ["rhs", "RHS"]]);
  renderTable("resourceCeilingsTable", payload.resourceCeilings || [], [["carrier", "Resource"], ["year", "Year"], ["ceiling", "Ceiling"], ["from_asset", "From"], ["to_asset", "To"]]);
  renderTable("investmentGroupsTable", payload.investmentGroups || [], [["name", "Group"], ["year", "Year"], ["sense", "Sense"], ["rhs", "RHS"], ["invest_method", "Method"]]);
  const regionalColumns = payload.regionalCaps?.length ? Object.keys(payload.regionalCaps[0]).map((key) => [key, fallbackName(key)]) : [];
  renderTable("regionalCapsTable", payload.regionalCaps || [], regionalColumns);
}

async function loadReviewRegional({ redrawMap } = {}) {
  const sequence = ++state.regionalReviewSequence;
  const dataset = $("reviewDataset").value;
  const requestedRegion = $("reviewRegion").value;
  // Picking another node only changes the side panels; redrawing the map would reset zoom and pan.
  const rebuildMap = redrawMap ?? (state.reviewRegionMapDataset !== dataset);
  if (rebuildMap) showVisualizationLoading("reviewRegionMap", "Loading regional inventory");
  const payload = await query("/api/input-review", { dataset, section: "regional", region: requestedRegion });
  if (sequence !== state.regionalReviewSequence) return;
  const previous = $("reviewRegion").value;
  const spatialRegions = (payload.regions || []).filter((item) => /^CL\d+$/.test(item.id));
  // A national input carries no CL prefixes, so its own single node is listed instead.
  const listedRegions = spatialRegions.length ? spatialRegions : (payload.regions || []);
  $("reviewRegion").innerHTML = listedRegions.map((item) => `<option value="${escapeHtml(item.id)}">${escapeHtml(item.id)} · ${formatNumber(item.assetCount, 0)} assets · ${formatNumber(item.connectionCount, 0)} links</option>`).join("");
  $("reviewRegion").value = listedRegions.some((item) => item.id === previous) ? previous : payload.selected || "";
  const selectedRegion = (payload.regions || []).find((item) => item.id === payload.selected) || {};
  $("reviewRegionSummary").textContent = payload.regional
    ? `${spatialRegions.length} regions · ${formatNumber((payload.connections || []).length, 0)} directed infrastructure links`
    : `Single-node input · ${listedRegions.length} node${listedRegions.length === 1 ? "" : "s"} · no inter-node transport`;
  $("reviewRegionTitle").textContent = payload.regional ? `${payload.selected} regional system` : `${payload.selected} single-node system`;
  const metrics = [["Assets", selectedRegion.assetCount], ["Technologies", selectedRegion.technologyCount], ["Activity hubs", selectedRegion.activityCount], ["Local flows", selectedRegion.flowCount], ["Infrastructure links", selectedRegion.connectionCount], ["Connected regions", new Set((payload.selectedConnections || []).flatMap((row) => [row.source, row.target]).filter((id) => id !== payload.selected)).size]];
  $("reviewRegionMetrics").innerHTML = metrics.map(([label, value]) => `<div><span>${escapeHtml(label)}</span><strong>${formatNumber(value, 0)}</strong></div>`).join("");
  const maximumSector = Math.max(1, ...(payload.sectors || []).map((row) => Number(row.value)));
  $("reviewRegionSectors").innerHTML = (payload.sectors || []).slice(0, 10).map((row) => `<div class="regional-sector-row"><span title="${escapeHtml(row.group)}">${escapeHtml(row.group)}</span><div class="regional-sector-bar"><i style="width:${100 * Number(row.value) / maximumSector}%"></i></div><strong>${formatNumber(row.value, 0)}</strong></div>`).join("") || '<span class="subtle">No sector metadata</span>';
  const connectionRows = (payload.selectedConnections || []).map((row) => ({ ...row, direction: row.source === payload.selected ? "Outbound" : "Inbound", counterpart: row.source === payload.selected ? row.target : row.source, carrier_label: regionalCarrier(row.carrier).label }));
  renderTable("reviewRegionConnections", connectionRows, [["direction", "Direction", "literal"], ["counterpart", "Region", "literal"], ["carrier_label", "Carrier", "literal"], ["infrastructures", "Infrastructure", "literal"], ["infrastructure_types", "Type", "literal"]]);
  const assetRows = (payload.assets || []).map((row) => ({ ...row, asset_display: state.showIds ? row.asset : row.display_name || row.name }));
  renderTable("reviewRegionAssets", assetRows.slice(0, 300), [["asset_display", "Asset", "literal", "asset"], ["entity_kind", "Kind", "literal"], ["sector", "Sector", "literal"], ["subsector", "Subsector", "literal"]]);
  if (!listedRegions.length) { $("reviewRegionMap").className = "network-map empty"; $("reviewRegionMap").textContent = "This input database has no node metadata."; state.reviewRegionMapDataset = ""; return; }
  if (!rebuildMap && $("reviewRegionMap").querySelector("svg")) { updateReviewRegionSelection(payload); return; }
  const geography = await loadClusterGeography(listedRegions.map((region) => region.id || region));
  renderReviewRegionMap(payload, geography);
  state.reviewRegionMapDataset = dataset;
}

/** Re-highlight the selected node and its links in place, leaving the rendered map (and its zoom) untouched. */
function updateReviewRegionSelection(payload) {
  const host = $("reviewRegionMap");
  host.querySelectorAll("[data-review-region]").forEach((element) => element.classList.toggle("selected", element.dataset.reviewRegion === payload.selected));
  host.querySelectorAll(".regional-map-link").forEach((element) => {
    element.classList.toggle("connected", element.dataset.source === payload.selected || element.dataset.target === payload.selected);
    element.classList.toggle("selected-direction", element.dataset.source === payload.selected);
  });
}

// Cluster map layers, smallest first; a run is drawn with the first layer that covers its highest CL index.
const CLUSTER_MAP_LAYERS = [[30, "assets/maps/clusters_30.geojson"], [50, "assets/maps/clusters_50.geojson"]];

function clusterMapUrl(regionIds) {
  let highest = 0;
  for (const id of regionIds) {
    const match = /(?:^|__)CL(\d+)(?:_|$)/i.exec(String(id));
    if (match) highest = Math.max(highest, Number(match[1]));
  }
  const layer = CLUSTER_MAP_LAYERS.find(([count]) => highest <= count) || CLUSTER_MAP_LAYERS[CLUSTER_MAP_LAYERS.length - 1];
  return layer[1];
}

async function loadClusterGeography(regionIds) {
  const url = clusterMapUrl(regionIds || []);
  state.mapLayers = state.mapLayers || {};
  if (!state.mapLayers[url]) state.mapLayers[url] = await fetch(url).then((response) => response.json());
  state.mapData = state.mapLayers[url];
  return state.mapData;
}

function regionalCarrier(carrier) {
  if (/electric/i.test(carrier)) return { key: "electricity", label: "Electricity", color: "#d99f18" };
  if (/hydrogen/i.test(carrier)) return { key: "hydrogen", label: "Hydrogen", color: "#087f78" };
  if (/natural gas|methane/i.test(carrier)) return { key: "gas", label: "Natural gas", color: "#d75d42" };
  if (/emission|co2|carbon/i.test(carrier)) return { key: "co2", label: "CO₂", color: "#775b8f" };
  return { key: "other", label: carrier || "Other", color: "#657771" };
}

// Candidate label positions around a node, in base units, tried in order.
const MAP_LABEL_OFFSETS = [[5, 2.5, "start"], [-5, 2.5, "end"], [5, -4.5, "start"], [-5, -4.5, "end"], [0, -7.5, "middle"], [0, 10, "middle"]];

// Cluster centroids can sit a few km apart -- CL1 and CL31 in the 50-node map are
// 0.055 deg apart -- which stacks their labels into an unreadable blob. Walk the
// candidates and take the first that clears every label already placed.
function fanOutMapLabels(points, scale) {
  const placed = [], minimumGap = 8 * scale;
  return points.map((point) => {
    const fallback = MAP_LABEL_OFFSETS[0];
    const choice = MAP_LABEL_OFFSETS.find(([dx, dy]) => {
      const anchor = [point[0] + dx * scale, point[1] + dy * scale];
      return placed.every(([x, y]) => Math.hypot(x - anchor[0], y - anchor[1]) >= minimumGap);
    }) || fallback;
    placed.push([point[0] + choice[0] * scale, point[1] + choice[1] * scale]);
    return { dx: choice[0] * scale, dy: choice[1] * scale, anchor: choice[2] };
  });
}

function renderReviewRegionMap(payload, geography) {
  const host = $("reviewRegionMap"), width = 980, height = 720, padding = 42;
  host.className = "network-map conceptual";
  const points = geography.features.flatMap((feature) => flattenCoordinates(feature.geometry.coordinates));
  const xs = points.map((point) => point[0]), ys = points.map((point) => point[1]);
  const bounds = { minX: Math.min(...xs), maxX: Math.max(...xs), minY: Math.min(...ys), maxY: Math.max(...ys) };
  const scale = Math.min((width - 2 * padding) / (bounds.maxX - bounds.minX), (height - 2 * padding) / (bounds.maxY - bounds.minY));
  const project = ([x, y]) => [padding + (x - bounds.minX) * scale, height - padding - (y - bounds.minY) * scale];
  // A national input has no CL polygons, so the whole geography belongs to its one node.
  const regionOf = payload.regional ? (feature) => `CL${feature.properties.cluster_id}` : () => payload.selected;
  const clusterPoints = new Map();
  geography.features.forEach((feature) => {
    const id = regionOf(feature);
    clusterPoints.set(id, [...(clusterPoints.get(id) || []), ...flattenCoordinates(feature.geometry.coordinates)]);
  });
  const inventory = new Map((payload.regions || []).map((item) => [item.id, item]));
  const maximum = Math.max(1, ...[...clusterPoints.keys()].map((id) => Number(inventory.get(id)?.assetCount || 0)));
  const centers = new Map([...clusterPoints].map(([id, regionPoints]) => {
    const regionXs = regionPoints.map((point) => point[0]), regionYs = regionPoints.map((point) => point[1]);
    return [id, project([(Math.min(...regionXs) + Math.max(...regionXs)) / 2, (Math.min(...regionYs) + Math.max(...regionYs)) / 2])];
  }));
  const paths = geography.features.map((feature) => {
    const id = regionOf(feature), rings = feature.geometry.type === "Polygon" ? feature.geometry.coordinates : feature.geometry.coordinates.flat();
    const data = rings.map((ring) => ring.map((point, index) => `${index ? "L" : "M"}${project(point).join(",")}`).join(" ") + " Z").join(" ");
    const count = Number(inventory.get(id)?.assetCount || 0), opacity = .12 + .66 * count / maximum;
    const title = payload.regional ? `${feature.properties.statnaam} · ${id} · ${formatNumber(count, 0)} assets` : `${feature.properties.statnaam} · ${id}`;
    return `<path class="map-region ${id === payload.selected ? "selected" : ""}" data-review-region="${id}" d="${data}" style="fill:rgba(8,127,120,${opacity})"><title>${escapeHtml(title)}</title></path>`;
  }).join("");
  const activeCarriers = [...new Map((payload.connections || []).map((row) => { const style = regionalCarrier(row.carrier); return [style.key, style]; })).values()];
  const scaleLegend = payload.regional
    ? `<span><i class="node-symbol"></i>Circle size = assets in region</span><span><i class="count-symbol">#</i>Number below node ID = asset count</span><span><i class="density-symbol"></i>Darker region = more assets</span>`
    : `<span><i class="node-symbol"></i>Single node covering the whole modelled area</span><span><i class="count-symbol">#</i>Number below node ID = asset count</span>`;
  $("reviewRegionMapLegend").innerHTML = `${activeCarriers.map((item) => `<span><i style="background:${item.color}"></i>${escapeHtml(item.label)} link</span>`).join("")}${scaleLegend}`;
  const markers = activeCarriers.map((item) => `<marker id="regional-arrow-${item.key}" viewBox="0 0 10 10" refX="5" refY="5" markerWidth="5" markerHeight="5" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="${item.color}"></path></marker>`).join("");
  const carrierOffsets = new Map(activeCarriers.map((item, index) => [item.key, (index - (activeCarriers.length - 1) / 2) * 7]));
  const links = (payload.connections || []).filter((row) => centers.has(row.source) && centers.has(row.target)).map((row) => {
    const source = centers.get(row.source), target = centers.get(row.target), style = regionalCarrier(row.carrier), offset = carrierOffsets.get(style.key) || 0;
    const dx = target[0] - source[0], dy = target[1] - source[1], length = Math.max(1, Math.hypot(dx, dy)), control = [(source[0] + target[0]) / 2 - dy / length * offset, (source[1] + target[1]) / 2 + dx / length * offset];
    // Split the quadratic at its own midpoint so marker-mid can sit the arrowhead halfway along the link.
    const apex = [(source[0] + 2 * control[0] + target[0]) / 4, (source[1] + 2 * control[1] + target[1]) / 4];
    const firstControl = [(source[0] + control[0]) / 2, (source[1] + control[1]) / 2], secondControl = [(control[0] + target[0]) / 2, (control[1] + target[1]) / 2];
    const connected = row.source === payload.selected || row.target === payload.selected;
    return `<path class="regional-map-link ${connected ? "connected" : ""} ${row.source === payload.selected ? "selected-direction" : ""}" data-source="${escapeHtml(row.source)}" data-target="${escapeHtml(row.target)}" d="M${source.join(",")} Q${firstControl.join(",")} ${apex.join(",")} Q${secondControl.join(",")} ${target.join(",")}" stroke="${style.color}" marker-mid="url(#regional-arrow-${style.key})"><title>${escapeHtml(row.source)} → ${escapeHtml(row.target)} · ${escapeHtml(style.label)} · ${escapeHtml(row.infrastructures || "Infrastructure")}</title></path>`;
  }).join("");
  const nodes = [...centers].map(([id, [x, y]]) => {
    const item = inventory.get(id) || {}, selected = id === payload.selected, radius = 8 + 7 * Math.sqrt(Number(item.assetCount || 0) / maximum);
    return `<g class="regional-map-node ${selected ? "selected" : ""}" data-review-region="${id}" role="button" tabindex="0" transform="translate(${x},${y})"><title>${id} · ${formatNumber(item.assetCount, 0)} assets · ${formatNumber(item.technologyCount, 0)} technologies · ${formatNumber(item.connectionCount, 0)} links</title><circle r="${radius}"></circle><text class="region-id" y="-1">${id}</text><text class="asset-count" y="10">${formatNumber(item.assetCount, 0)}</text></g>`;
  }).join("");
  host.innerHTML = `<div class="network-zoom" aria-label="Regional map zoom controls"><button type="button" data-network-zoom="in" title="Zoom in">+</button><button type="button" data-network-zoom="out" title="Zoom out">−</button><button type="button" data-network-zoom="reset" title="Reset map">↺</button></div><svg viewBox="0 0 ${width} ${height}" role="img" aria-label="Regional assets and infrastructure network"><defs>${markers}</defs>${paths}<g class="regional-links">${links}</g><g class="regional-nodes">${nodes}</g></svg>`;
  const svg = host.querySelector("svg");
  installNetworkMapInteractions(svg, width, height, { x: 0, y: 0, width, height }, (view) => { host.dataset.viewWidth = String(view.width); });
  host.dataset.zoomEnabled = "true";
  const selectRegion = (element) => { if (Date.now() < (state.networkDraggedUntil || 0)) return; $("reviewRegion").value = element.dataset.reviewRegion; loadReviewRegional(); };
  host.querySelectorAll("[data-review-region]").forEach((element) => { element.addEventListener("click", () => selectRegion(element)); element.addEventListener("keydown", (event) => { if (event.key === "Enter" || event.key === " ") selectRegion(element); }); });
}

async function loadAssetGraph() {
  if (!$("reviewDataset")?.value || !$("reviewAsset").value) return;
  const sequence = ++state.assetGraphSequence;
  const selectedAsset = $("reviewAsset").value;
  showVisualizationLoading("assetGraph", "Loading asset topology");
  const payload = await query("/api/input-asset-graph", { dataset: $("reviewDataset").value, asset: selectedAsset });
  if (sequence !== state.assetGraphSequence || $("reviewAsset").value !== selectedAsset) return;
  renderAssetGraph(payload.asset, payload.links || [], payload.info || {});
  registerPlotDownload("assetGraph", payload.links || [], [["from_asset", "From"], ["to_asset", "To"], ["carrier", "Carrier"], ["value", "Annual flow"]], `${state.selectedRun}-topology-${payload.asset}.csv`);
}

/**
 * Inputs / focus / outputs SVG shared by the Summary topology view and the Stoichiometry sheet.
 * `inbound` and `outbound` items are `{ id, label, title, note }`; `note` is drawn beside the edge.
 */
function dependencyGraphMarkup({ focusLabel, focusId = "", inbound, outbound, ariaLabel, attribute = "data-asset" }) {
  const width = 1000, labelled = [...inbound, ...outbound].some((item) => item.note);
  const height = Math.max(220, Math.max(inbound.length, outbound.length) * (labelled ? 32 : 24) + 44);
  const centerX = width / 2, centerY = height / 2;
  const compactLabel = (label, limit) => String(label).length > limit ? `${String(label).slice(0, limit - 1)}…` : String(label);
  const node = (x, y, item, cls) => {
    const nodeWidth = cls === "focus" ? 200 : 170;
    const handle = item.id ? `${attribute}="${escapeHtml(item.id)}" role="button" tabindex="0"` : "";
    return `<g class="graph-node ${cls}" ${handle}><title>${escapeHtml(item.title || item.label)}</title><rect x="${x - nodeWidth / 2}" y="${y - 10}" width="${nodeWidth}" height="20" rx="4"></rect><text x="${x}" y="${y + 3}">${escapeHtml(compactLabel(item.label, cls === "focus" ? 36 : 31))}</text></g>`;
  };
  const positions = (items, x) => items.map((item, index) => ({ item, x, y: (index + 1) * height / (items.length + 1) }));
  const left = positions(inbound, 112), right = positions(outbound, width - 112);
  const edge = ({ item, x, y }, direction) => {
    const path = direction === "incoming"
      ? `M${x + 85},${y} C${centerX - 175},${y} ${centerX - 175},${centerY} ${centerX - 102},${centerY}`
      : `M${centerX + 102},${centerY} C${centerX + 175},${centerY} ${centerX + 175},${y} ${x - 85},${y}`;
    const note = item.note
      ? `<text class="graph-edge-label ${direction}" x="${direction === "incoming" ? x + 92 : x - 92}" y="${y - 7}">${escapeHtml(compactLabel(item.note, 34))}</text>`
      : "";
    return `<g class="graph-edge-group ${direction}"><path class="graph-edge ${direction}" d="${path}" marker-end="url(#dependency-arrow-${direction})"><title>${escapeHtml(item.edgeTitle || item.title || item.label)}</title></path><path class="graph-flow-particles ${direction}" d="${path}" pathLength="100"></path>${note}</g>`;
  };
  const edges = [...left.map((item) => edge(item, "incoming")), ...right.map((item) => edge(item, "outgoing"))].join("");
  const nodes = [
    ...left.map(({ item, x, y }) => node(x, y, item, "source")),
    node(centerX, centerY, { label: focusLabel, id: focusId }, "focus"),
    ...right.map(({ item, x, y }) => node(x, y, item, "target")),
  ].join("");
  const markers = ["incoming", "outgoing"].map((direction) => `<marker id="dependency-arrow-${direction}" viewBox="0 0 10 10" refX="8" refY="5" markerUnits="userSpaceOnUse" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="${direction === "incoming" ? "#16856c" : "#c74435"}"></path></marker>`).join("");
  return `<svg viewBox="0 0 ${width} ${height}" role="img" aria-label="${escapeHtml(ariaLabel)}"><defs>${markers}</defs><text class="graph-column-label" x="112" y="16">INPUTS · ${inbound.length}</text><text class="graph-column-label" x="${centerX}" y="16">SELECTED ASSET</text><text class="graph-column-label" x="${width - 112}" y="16">OUTPUTS · ${outbound.length}</text>${edges}${nodes}</svg>`;
}

function renderDependencySummary(id, facts) {
  $(id).innerHTML = facts
    .filter(([, value]) => value != null && value !== "")
    .map(([label, value]) => `<div><span>${escapeHtml(label)}</span><strong title="${escapeHtml(value)}">${escapeHtml(value)}</strong></div>`)
    .join("");
}

function renderAssetGraph(asset, links, info = {}) {
  const host = $("assetGraph"); host.className = "asset-graph";
  const inbound = links.filter((link) => link.to_asset === asset), outbound = links.filter((link) => link.from_asset === asset);
  const carriers = [...new Set(links.map((link) => link.carrier).filter(Boolean))];
  renderDependencySummary("assetGraphSummary", [
    ["Name", info.name || reviewName(asset)], ["Kind", [info.entity_kind, info.tulipa_type].filter(Boolean).join(" · ")],
    ["Sector", info.sector], ["Subsector", info.subsector], ["Units", modelUnit(info.units, "-")],
    ["Connections", `${inbound.length} in · ${outbound.length} out`], ["Carriers", carriers.join(", ") || "None"],
  ]);
  const item = (row, counterpart, direction) => ({
    id: counterpart, label: reviewName(counterpart), title: reviewName(counterpart),
    edgeTitle: `${direction === "incoming" ? "Into" : "Out of"} ${reviewName(asset)} · ${row.carrier || "Flow"}${row.is_transport ? " · transport" : ""}`,
  });
  host.innerHTML = dependencyGraphMarkup({
    focusLabel: reviewName(asset),
    inbound: inbound.map((row) => item(row, row.from_asset, "incoming")),
    outbound: outbound.map((row) => item(row, row.to_asset, "outgoing")),
    ariaLabel: `Inputs and outputs for ${reviewName(asset)}`,
  });
  const traverse = async (element) => {
    $("reviewAsset").value = element.dataset.asset;
    await loadAssetGraph();
  };
  host.querySelectorAll("[data-asset]").forEach((element) => {
    element.addEventListener("click", () => traverse(element));
    element.addEventListener("keydown", (event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); traverse(element); } });
  });
}