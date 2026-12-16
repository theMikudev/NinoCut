//! Automated usage benchmark report schema, aggregation, and deterministic SVG.
//!
//! The JSON document is the machine-readable contract
//! (`ninocut.usage-benchmark/v1`). Rendering the SVG is a pure function of the
//! report: it never reads the clock, the environment, or external assets.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// Schema identifier of `docs/usage-benchmark.json`.
pub const USAGE_BENCHMARK_SCHEMA: &str = "ninocut.usage-benchmark/v1";
/// Nominal width of the rendered SVG card.
pub const USAGE_BENCHMARK_SVG_WIDTH: u32 = 920;
/// Nominal height of the rendered SVG card.
pub const USAGE_BENCHMARK_SVG_HEIGHT: u32 = 540;

const COLOR_BACKGROUND: &str = "#0d1117";
const COLOR_PANEL: &str = "#161b22";
const COLOR_BORDER: &str = "#30363d";
const COLOR_GRID: &str = "#21262d";
const COLOR_TEXT: &str = "#f0f6fc";
const COLOR_SECONDARY: &str = "#8b949e";
const COLOR_ACCENT: &str = "#79c0ff";
const COLOR_IDLE: &str = "#3fb950";
const COLOR_ACTIVE: &str = "#f78166";

/// Top-level usage benchmark report serialized to JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageBenchmarkReport {
    pub schema: String,
    pub version: String,
    pub source_commit: Option<String>,
    pub generated_unix: u64,
    pub runner: RunnerInfo,
    pub counts: Vec<u32>,
    pub results: Vec<CountResult>,
}

/// Machine metadata captured while the benchmark ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunnerInfo {
    pub os: String,
    pub arch: String,
    pub cpu_threads: u32,
    pub total_ram_bytes: u64,
}

/// Idle and active measurements for one instance count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CountResult {
    pub instances: u32,
    pub idle: UsageMeasurement,
    pub active: UsageMeasurement,
}

/// One aggregated measurement round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageMeasurement {
    pub instances: u32,
    pub alive: u32,
    pub rss_total_bytes: u64,
    pub rss_per_instance_bytes: u64,
    pub rss_peak_total_bytes: u64,
    pub cpu_process_percent_sum: f64,
    pub cpu_percent_of_machine: f64,
    pub cpu_system_percent: f64,
    pub gpu_memory_bytes: Option<u64>,
}

/// Small identity block embedded in summaries and artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBenchmarkManifest {
    pub schema: String,
    pub version: String,
    pub source_commit: Option<String>,
    pub generated_unix: u64,
}

/// One instantaneous sample from a measurement round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasurementSample {
    pub rss_total_bytes: u64,
    pub cpu_process_percent_sum: f64,
    pub cpu_system_percent: f64,
    pub alive: u32,
}

impl UsageBenchmarkReport {
    /// Build a report with the canonical schema identifier.
    pub fn new(
        version: impl Into<String>,
        source_commit: Option<String>,
        generated_unix: u64,
        runner: RunnerInfo,
        counts: Vec<u32>,
        results: Vec<CountResult>,
    ) -> Self {
        Self {
            schema: USAGE_BENCHMARK_SCHEMA.to_string(),
            version: version.into(),
            source_commit,
            generated_unix,
            runner,
            counts,
            results,
        }
    }

    /// Identity manifest for the report.
    #[must_use]
    pub fn manifest(&self) -> UsageBenchmarkManifest {
        UsageBenchmarkManifest {
            schema: self.schema.clone(),
            version: self.version.clone(),
            source_commit: self.source_commit.clone(),
            generated_unix: self.generated_unix,
        }
    }

    /// Look up one instance count.
    #[must_use]
    pub fn result_for(&self, instances: u32) -> Option<&CountResult> {
        self.results
            .iter()
            .find(|result| result.instances == instances)
    }

    /// Result used for the SVG footer: 100 instances when present, otherwise
    /// the largest measured count.
    #[must_use]
    pub fn primary_result(&self) -> Option<&CountResult> {
        self.result_for(100)
            .or_else(|| self.results.iter().max_by_key(|result| result.instances))
    }

    /// GPU memory reported by any measurement, preferring the primary result.
    #[must_use]
    pub fn latest_gpu_memory_bytes(&self) -> Option<u64> {
        if let Some(result) = self.primary_result() {
            if let Some(bytes) = result.active.gpu_memory_bytes.or(result.idle.gpu_memory_bytes) {
                return Some(bytes);
            }
        }
        self.results.iter().find_map(|result| {
            result
                .active
                .gpu_memory_bytes
                .or(result.idle.gpu_memory_bytes)
        })
    }

    /// Concise human-readable lines for stderr logs.
    #[must_use]
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        lines.push(format!(
            "NinoCut usage benchmark {} ({})",
            self.version, self.schema
        ));
        match &self.source_commit {
            Some(commit) if !commit.trim().is_empty() => {
                lines.push(format!("source commit: {}", commit.trim()));
            }
            _ => lines.push("source commit: unknown".to_string()),
        }
        lines.push(format!(
            "runner: {} {} | {} threads | {} MiB RAM",
            self.runner.os,
            self.runner.arch,
            self.runner.cpu_threads,
            format_mib(self.runner.total_ram_bytes)
        ));
        let counts = if self.counts.is_empty() {
            "none".to_string()
        } else {
            self.counts
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        lines.push(format!("counts: {counts}"));
        for result in &self.results {
            let gpu = match self.latest_gpu_memory_bytes() {
                Some(bytes) => format!("{} MiB", format_mib(bytes)),
                None => "n/a".to_string(),
            };
            lines.push(format!(
                "  {} instances: idle {} MiB / {} CPU | active {} MiB / {} CPU | peak RSS {} MiB | GPU {}",
                result.instances,
                format_mib(result.idle.rss_total_bytes),
                format_percent(result.idle.cpu_percent_of_machine),
                format_mib(result.active.rss_total_bytes),
                format_percent(result.active.cpu_percent_of_machine),
                format_mib(result.active.rss_peak_total_bytes.max(result.idle.rss_peak_total_bytes)),
                gpu
            ));
        }
        lines
    }
}

/// Aggregate instantaneous samples into one measurement record.
///
/// Mean RSS and mean CPU values are averaged over all samples. Peak RSS is the
/// maximum sum across samples. `alive` is the minimum alive count observed so
/// a process that disappears during sampling is visible in the report.
#[must_use]
pub fn aggregate_measurement(
    instances: u32,
    logical_cpu_count: u32,
    gpu_memory_bytes: Option<u64>,
    samples: &[MeasurementSample],
) -> UsageMeasurement {
    if samples.is_empty() {
        return UsageMeasurement {
            instances,
            alive: 0,
            rss_total_bytes: 0,
            rss_per_instance_bytes: 0,
            rss_peak_total_bytes: 0,
            cpu_process_percent_sum: 0.0,
            cpu_percent_of_machine: 0.0,
            cpu_system_percent: 0.0,
            gpu_memory_bytes,
        };
    }
    let sample_count = samples.len() as u128;
    let mut rss_sum: u128 = 0;
    let mut rss_peak = 0u64;
    let mut alive = u32::MAX;
    let mut cpu_process_sum = 0.0f64;
    let mut cpu_system_sum = 0.0f64;
    for sample in samples {
        rss_sum += u128::from(sample.rss_total_bytes);
        rss_peak = rss_peak.max(sample.rss_total_bytes);
        alive = alive.min(sample.alive);
        cpu_process_sum += sanitize_non_negative(sample.cpu_process_percent_sum);
        cpu_system_sum += sanitize_percent(sample.cpu_system_percent);
    }
    let rss_total = (rss_sum / sample_count).min(u128::from(u64::MAX)) as u64;
    let rss_per_instance = rss_total / u64::from(instances.max(1));
    let mean_process_cpu = cpu_process_sum / sample_count as f64;
    let logical_cpus = f64::from(logical_cpu_count.max(1));
    let cpu_percent_of_machine = sanitize_percent(mean_process_cpu / logical_cpus);
    let cpu_system_percent = sanitize_percent(cpu_system_sum / sample_count as f64);
    UsageMeasurement {
        instances,
        alive,
        rss_total_bytes: rss_total,
        rss_per_instance_bytes: rss_per_instance,
        rss_peak_total_bytes: rss_peak,
        cpu_process_percent_sum: round_metric(mean_process_cpu),
        cpu_percent_of_machine: round_metric(cpu_percent_of_machine),
        cpu_system_percent: round_metric(cpu_system_percent),
        gpu_memory_bytes,
    }
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

fn sanitize_percent(value: f64) -> f64 {
    sanitize_non_negative(value).min(100.0)
}

fn round_metric(value: f64) -> f64 {
    (sanitize_non_negative(value) * 100.0).round() / 100.0
}

/// Format bytes as MiB with one decimal place and no suffix.
#[must_use]
pub fn format_mib(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1024.0 * 1024.0))
}

/// Format a percentage value with one decimal place, clamped to 0..=100.
#[must_use]
pub fn format_percent(value: f64) -> String {
    format!("{:.1}%", sanitize_percent(value))
}

/// Format a Unix timestamp as a UTC ISO date (`YYYY-MM-DD`).
#[must_use]
pub fn format_utc_date(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}")
}

/// Escape dynamic text for XML text nodes and attributes.
#[must_use]
pub fn xml_escape(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&apos;"),
            control if control.is_control() => {}
            other => output.push(other),
        }
    }
    output
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let count = input.chars().count();
    if count <= max_chars {
        return input.to_string();
    }
    if max_chars <= 3 {
        return input.chars().take(max_chars).collect();
    }
    let mut output: String = input.chars().take(max_chars - 3).collect();
    output.push_str("...");
    output
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelKind {
    Memory,
    Cpu,
}

#[derive(Debug, Clone, PartialEq)]
struct PanelGroup {
    label: String,
    idle_value: f64,
    active_value: f64,
    idle_label: String,
    active_label: String,
}

fn panel_groups(report: &UsageBenchmarkReport, kind: PanelKind) -> Vec<PanelGroup> {
    let labels: Vec<u32> = if report.counts.is_empty() {
        report
            .results
            .iter()
            .map(|result| result.instances)
            .collect()
    } else {
        report.counts.clone()
    };
    labels
        .into_iter()
        .map(|count| {
            let result = report.result_for(count);
            let idle_rss = result.map_or(0, |value| value.idle.rss_total_bytes);
            let active_rss = result.map_or(0, |value| value.active.rss_total_bytes);
            let idle_cpu = result.map_or(0.0, |value| value.idle.cpu_percent_of_machine);
            let active_cpu = result.map_or(0.0, |value| value.active.cpu_percent_of_machine);
            match kind {
                PanelKind::Memory => PanelGroup {
                    label: count.to_string(),
                    idle_value: sanitize_non_negative(idle_rss as f64 / (1024.0 * 1024.0)),
                    active_value: sanitize_non_negative(active_rss as f64 / (1024.0 * 1024.0)),
                    idle_label: format_mib(idle_rss),
                    active_label: format_mib(active_rss),
                },
                PanelKind::Cpu => PanelGroup {
                    label: count.to_string(),
                    idle_value: sanitize_percent(idle_cpu),
                    active_value: sanitize_percent(active_cpu),
                    idle_label: format_percent(idle_cpu),
                    active_label: format_percent(active_cpu),
                },
            }
        })
        .collect()
}

fn panel_scale_max(groups: &[PanelGroup], kind: PanelKind) -> f64 {
    match kind {
        PanelKind::Cpu => 100.0,
        PanelKind::Memory => {
            let max = groups
                .iter()
                .flat_map(|group| [group.idle_value, group.active_value])
                .fold(0.0f64, f64::max);
            if max.is_finite() && max > 0.0 {
                max * 1.18
            } else {
                1.0
            }
        }
    }
}

fn draw_bar(
    svg: &mut String,
    x: f64,
    width: f64,
    value: f64,
    scale_max: f64,
    plot_bottom: f64,
    plot_height: f64,
    color: &str,
    label: &str,
) {
    let safe_value = sanitize_non_negative(value);
    let scale = if scale_max.is_finite() && scale_max > 0.0 {
        scale_max
    } else {
        1.0
    };
    let bar_height = ((safe_value / scale) * plot_height).clamp(0.0, plot_height);
    if bar_height > 0.0 {
        let bar_y = plot_bottom - bar_height;
        let _ = writeln!(
            svg,
            r##"  <rect x="{x:.1}" y="{bar_y:.1}" width="{width:.1}" height="{bar_height:.1}" rx="3" fill="{color}"/>"##
        );
    }
    let label_y = plot_bottom - bar_height - 6.0;
    let center = x + width / 2.0;
    let _ = writeln!(
        svg,
        r##"  <text x="{center:.1}" y="{label_y:.1}" text-anchor="middle" fill="{COLOR_TEXT}" font-size="10" font-weight="600">{}</text>"##,
        xml_escape(label)
    );
}

fn render_panel(
    svg: &mut String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    title: &str,
    kind: PanelKind,
    groups: &[PanelGroup],
) {
    let _ = writeln!(
        svg,
        r##"  <rect x="{x:.1}" y="{y:.1}" width="{width:.1}" height="{height:.1}" rx="12" fill="{COLOR_PANEL}" stroke="{COLOR_BORDER}" stroke-width="1"/>"##
    );
    let _ = writeln!(
        svg,
        r##"  <text x="{:.1}" y="{:.1}" fill="{COLOR_TEXT}" font-size="15" font-weight="600">{}</text>"##,
        x + 18.0,
        y + 28.0,
        xml_escape(title)
    );
    let plot_left = x + 24.0;
    let plot_right = x + width - 24.0;
    let plot_top = y + 62.0;
    let plot_bottom = y + height - 44.0;
    let plot_height = plot_bottom - plot_top;
    if plot_height <= 0.0 || plot_right <= plot_left {
        return;
    }
    for step in 1..=4 {
        let grid_y = plot_bottom - plot_height * (step as f64 / 4.0);
        let _ = writeln!(
            svg,
            r##"  <line x1="{plot_left:.1}" y1="{grid_y:.1}" x2="{plot_right:.1}" y2="{grid_y:.1}" stroke="{COLOR_GRID}" stroke-width="1" stroke-dasharray="3 4"/>"##
        );
    }
    let _ = writeln!(
        svg,
        r##"  <line x1="{plot_left:.1}" y1="{plot_bottom:.1}" x2="{plot_right:.1}" y2="{plot_bottom:.1}" stroke="{COLOR_BORDER}" stroke-width="1"/>"##
    );
    if groups.is_empty() {
        let _ = writeln!(
            svg,
            r##"  <text x="{:.1}" y="{:.1}" text-anchor="middle" fill="{COLOR_SECONDARY}" font-size="12">No data</text>"##,
            (plot_left + plot_right) / 2.0,
            (plot_top + plot_bottom) / 2.0
        );
        return;
    }
    let scale_max = panel_scale_max(groups, kind);
    let group_width = (plot_right - plot_left) / groups.len() as f64;
    let bar_width = (group_width * 0.24).clamp(8.0, 30.0);
    let bar_gap = (bar_width * 0.28).clamp(3.0, 10.0);
    let group_label_y = plot_bottom + 22.0;
    for (index, group) in groups.iter().enumerate() {
        let center = plot_left + group_width * (index as f64 + 0.5);
        let idle_x = center - bar_gap / 2.0 - bar_width;
        let active_x = center + bar_gap / 2.0;
        draw_bar(
            svg,
            idle_x,
            bar_width,
            group.idle_value,
            scale_max,
            plot_bottom,
            plot_height,
            COLOR_IDLE,
            &group.idle_label,
        );
        draw_bar(
            svg,
            active_x,
            bar_width,
            group.active_value,
            scale_max,
            plot_bottom,
            plot_height,
            COLOR_ACTIVE,
            &group.active_label,
        );
        let _ = writeln!(
            svg,
            r##"  <text x="{center:.1}" y="{group_label_y:.1}" text-anchor="middle" fill="{COLOR_SECONDARY}" font-size="12">{}</text>"##,
            xml_escape(&group.label)
        );
    }
}

/// Render the usage benchmark report as a self-contained SVG card.
///
/// Output is deterministic for a given report and safe for both light and dark
/// GitHub themes because the card paints its own dark background.
#[must_use]
pub fn render_usage_svg(report: &UsageBenchmarkReport) -> String {
    let width = USAGE_BENCHMARK_SVG_WIDTH;
    let height = USAGE_BENCHMARK_SVG_HEIGHT;
    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-label="NinoCut usage benchmark" font-family="Segoe UI, Ubuntu, Cantarell, Noto Sans, sans-serif">"#
    );
    let _ = writeln!(
        svg,
        r##"  <rect x="0" y="0" width="{width}" height="{height}" fill="{COLOR_BACKGROUND}"/>"##
    );
    let _ = writeln!(
        svg,
        r##"  <rect x="1" y="1" width="{}" height="{}" rx="16" fill="{COLOR_BACKGROUND}" stroke="{COLOR_BORDER}" stroke-width="1"/>"##,
        width - 2,
        height - 2
    );
    let _ = writeln!(
        svg,
        r##"  <text x="32" y="46" fill="{COLOR_TEXT}" font-size="26" font-weight="700">NinoCut usage benchmark</text>"##
    );

    let version_text = if report.version.trim().is_empty() {
        "unknown".to_string()
    } else {
        report.version.trim().to_string()
    };
    let badge_raw = truncate_chars(&format!("latest release {version_text}"), 36);
    let badge_chars = badge_raw.chars().count() as f64;
    let badge_width = (badge_chars * 7.0 + 28.0).clamp(150.0, 300.0);
    let badge_x = f64::from(width) - 32.0 - badge_width;
    let badge_text_x = f64::from(width) - 46.0;
    let _ = writeln!(
        svg,
        r##"  <rect x="{badge_x:.1}" y="22" width="{badge_width:.1}" height="28" rx="14" fill="{COLOR_PANEL}" stroke="{COLOR_ACCENT}" stroke-width="1"/>"##
    );
    let _ = writeln!(
        svg,
        r##"  <text x="{badge_text_x:.1}" y="40" text-anchor="end" fill="{COLOR_ACCENT}" font-size="12" font-weight="600">{}</text>"##,
        xml_escape(&badge_raw)
    );

    let counts_text = if report.counts.is_empty() {
        "none".to_string()
    } else {
        report
            .counts
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let subtitle = format!(
        "Instances per scenario: {}  ·  {} UTC",
        counts_text,
        format_utc_date(report.generated_unix)
    );
    let _ = writeln!(
        svg,
        r##"  <text x="32" y="74" fill="{COLOR_SECONDARY}" font-size="13">{}</text>"##,
        xml_escape(&subtitle)
    );

    let panel_y = 96.0;
    let panel_height = 350.0;
    let panel_width = 418.0;
    let left_x = 32.0;
    let right_x = left_x + panel_width + 20.0;
    let memory_groups = panel_groups(report, PanelKind::Memory);
    let cpu_groups = panel_groups(report, PanelKind::Cpu);
    render_panel(
        &mut svg,
        left_x,
        panel_y,
        panel_width,
        panel_height,
        "Memory (total RSS, MiB)",
        PanelKind::Memory,
        &memory_groups,
    );
    render_panel(
        &mut svg,
        right_x,
        panel_y,
        panel_width,
        panel_height,
        "CPU load (% of machine)",
        PanelKind::Cpu,
        &cpu_groups,
    );

    let legend_y = 468.0;
    let _ = writeln!(
        svg,
        r##"  <rect x="380" y="{:.1}" width="12" height="12" rx="3" fill="{COLOR_IDLE}"/>"##,
        legend_y - 10.0
    );
    let _ = writeln!(
        svg,
        r##"  <text x="400" y="{legend_y:.1}" fill="{COLOR_SECONDARY}" font-size="12">Idle</text>"##
    );
    let _ = writeln!(
        svg,
        r##"  <rect x="466" y="{:.1}" width="12" height="12" rx="3" fill="{COLOR_ACTIVE}"/>"##,
        legend_y - 10.0
    );
    let _ = writeln!(
        svg,
        r##"  <text x="486" y="{legend_y:.1}" fill="{COLOR_SECONDARY}" font-size="12">Active load</text>"##
    );

    let gpu_text = match report.latest_gpu_memory_bytes() {
        Some(bytes) => format!("GPU memory: {} MiB", format_mib(bytes)),
        None => "GPU memory: n/a on this runner".to_string(),
    };
    let footer = match report.primary_result() {
        Some(result) => format!(
            "Per instance @ {}: idle {} MiB RSS, active {} MiB RSS · machine CPU load: idle {}, active {} · {}",
            result.instances,
            format_mib(result.idle.rss_per_instance_bytes),
            format_mib(result.active.rss_per_instance_bytes),
            format_percent(result.idle.cpu_percent_of_machine),
            format_percent(result.active.cpu_percent_of_machine),
            gpu_text
        ),
        None => format!("No benchmark results · {gpu_text}"),
    };
    let footer_size = if footer.chars().count() > 130 {
        9.5
    } else {
        11.0
    };
    let _ = writeln!(
        svg,
        r##"  <text x="32" y="508" fill="{COLOR_SECONDARY}" font-size="{footer_size:.1}">{}</text>"##,
        xml_escape(&footer)
    );
    let _ = writeln!(svg, "</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::{
        aggregate_measurement, format_mib, format_percent, format_utc_date, render_usage_svg,
        xml_escape, CountResult, MeasurementSample, RunnerInfo, UsageBenchmarkReport,
        UsageMeasurement, USAGE_BENCHMARK_SCHEMA,
    };

    fn measurement(instances: u32, rss: u64, cpu: f64) -> UsageMeasurement {
        UsageMeasurement {
            instances,
            alive: instances,
            rss_total_bytes: rss,
            rss_per_instance_bytes: rss / u64::from(instances.max(1)),
            rss_peak_total_bytes: rss,
            cpu_process_percent_sum: cpu,
            cpu_percent_of_machine: (cpu / 4.0).clamp(0.0, 100.0),
            cpu_system_percent: (cpu / 4.0).clamp(0.0, 100.0),
            gpu_memory_bytes: None,
        }
    }

    fn report() -> UsageBenchmarkReport {
        UsageBenchmarkReport::new(
            "v1.2.3",
            Some("abcdef123456".to_string()),
            1_700_000_000,
            RunnerInfo {
                os: "windows".to_string(),
                arch: "x86_64".to_string(),
                cpu_threads: 4,
                total_ram_bytes: 8 * 1024 * 1024 * 1024,
            },
            vec![10, 50, 100],
            vec![
                CountResult {
                    instances: 10,
                    idle: measurement(10, 100 * 1024 * 1024, 10.0),
                    active: measurement(10, 400 * 1024 * 1024, 120.0),
                },
                CountResult {
                    instances: 50,
                    idle: measurement(50, 500 * 1024 * 1024, 50.0),
                    active: measurement(50, 2_000 * 1024 * 1024, 600.0),
                },
                CountResult {
                    instances: 100,
                    idle: measurement(100, 1_000 * 1024 * 1024, 100.0),
                    active: measurement(100, 4_000 * 1024 * 1024, 1_200.0),
                },
            ],
        )
    }

    #[test]
    fn json_round_trip_preserves_fields() {
        let report = report();
        let json = serde_json::to_value(&report).expect("serialize");
        assert_eq!(json["schema"], USAGE_BENCHMARK_SCHEMA);
        assert_eq!(json["runner"]["cpu_threads"], 4);
        assert!(json["results"][0]["idle"]["gpu_memory_bytes"].is_null());
        let parsed: UsageBenchmarkReport =
            serde_json::from_value(json).expect("deserialize");
        assert_eq!(parsed, report);
    }

    #[test]
    fn formatting_helpers_are_bounded() {
        assert_eq!(format_mib(0), "0.0");
        assert_eq!(format_mib(1024 * 1024), "1.0");
        assert_eq!(format_mib(3 * 1024 * 1024 / 2), "1.5");
        assert_eq!(format_percent(42.123), "42.1%");
        assert_eq!(format_percent(-1.0), "0.0%");
        assert_eq!(format_percent(150.0), "100.0%");
        assert_eq!(format_percent(f64::NAN), "0.0%");
        assert_eq!(format_utc_date(0), "1970-01-01");
        assert_eq!(format_utc_date(1_700_000_000), "2023-11-14");
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }

    #[test]
    fn aggregation_averages_samples_and_tracks_peak() {
        let samples = vec![
            MeasurementSample {
                rss_total_bytes: 100,
                cpu_process_percent_sum: 120.0,
                cpu_system_percent: 40.0,
                alive: 3,
            },
            MeasurementSample {
                rss_total_bytes: 200,
                cpu_process_percent_sum: 80.0,
                cpu_system_percent: 60.0,
                alive: 3,
            },
        ];
        let aggregated = aggregate_measurement(3, 4, None, &samples);
        assert_eq!(aggregated.alive, 3);
        assert_eq!(aggregated.rss_total_bytes, 150);
        assert_eq!(aggregated.rss_peak_total_bytes, 200);
        assert_eq!(aggregated.rss_per_instance_bytes, 50);
        assert_eq!(aggregated.cpu_process_percent_sum, 100.0);
        assert_eq!(aggregated.cpu_percent_of_machine, 25.0);
        assert_eq!(aggregated.cpu_system_percent, 50.0);
        assert_eq!(aggregated.gpu_memory_bytes, None);
    }

    #[test]
    fn svg_contains_expected_labels_and_values() {
        let svg = render_usage_svg(&report());
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains(r#"width="920" height="540""#));
        assert!(svg.contains("#0d1117"));
        assert!(svg.contains("latest release v1.2.3"));
        assert!(svg.contains("Memory (total RSS, MiB)"));
        assert!(svg.contains("CPU load (% of machine)"));
        assert!(svg.contains(">10<"));
        assert!(svg.contains(">50<"));
        assert!(svg.contains(">100<"));
        assert!(svg.contains("Idle"));
        assert!(svg.contains("Active load"));
        assert!(svg.contains("2023-11-14 UTC"));
        assert!(svg.contains("Per instance @ 100"));
        assert!(svg.contains("GPU memory: n/a on this runner"));
        assert!(svg.ends_with("</svg>\n"));
    }

    #[test]
    fn svg_escapes_dynamic_text_and_handles_empty_data() {
        let mut report = report();
        report.version = "v1.0.0<&\">".to_string();
        report.results.clear();
        report.counts.clear();
        let svg = render_usage_svg(&report);
        assert!(svg.contains("v1.0.0&lt;&amp;&quot;&gt;"));
        assert!(!svg.contains("<&"));
        assert!(svg.contains("No data"));
        assert!(!svg.contains("NaN"));
        assert!(svg.contains("GPU memory: n/a on this runner"));
    }
}
