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
pub const USAGE_BENCHMARK_SVG_HEIGHT: u32 = 556;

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

fn group_digits(digits: &str) -> String {
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(character);
    }
    grouped
}

fn group_numeric(value: &str) -> String {
    let (sign, rest) = match value.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", value),
    };
    match rest.split_once('.') {
        Some((integer, fraction)) => format!("{sign}{}.{fraction}", group_digits(integer)),
        None => format!("{sign}{}", group_digits(rest)),
    }
}

fn format_grouped_integer(value: f64) -> String {
    let rounded = if value.is_finite() { value.round() as i64 } else { 0 };
    let sign = if rounded < 0 { "-" } else { "" };
    format!("{sign}{}", group_digits(&rounded.unsigned_abs().to_string()))
}

fn percentage_number(value: f64) -> String {
    let formatted = format_percent(value);
    formatted.trim_end_matches('%').to_string()
}

fn join_counts_or(counts: &[u32]) -> String {
    match counts {
        [] => String::new(),
        [one] => one.to_string(),
        [first, second] => format!("{first} or {second}"),
        many => {
            let split = many.len() - 1;
            let last = many[split];
            format!(
                "{} or {last}",
                many[..split].iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            )
        }
    }
}

fn join_counts_and(counts: &[u32]) -> String {
    match counts {
        [] => "no".to_string(),
        [one] => one.to_string(),
        [first, second] => format!("{first} and {second}"),
        many => {
            let split = many.len() - 1;
            let last = many[split];
            format!(
                "{} and {last}",
                many[..split].iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
            )
        }
    }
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

fn report_counts(report: &UsageBenchmarkReport) -> Vec<u32> {
    if report.counts.is_empty() {
        report.results.iter().map(|result| result.instances).collect()
    } else {
        report.counts.clone()
    }
}

fn panel_groups(report: &UsageBenchmarkReport, kind: PanelKind) -> Vec<PanelGroup> {
    report_counts(report)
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
                    idle_label: group_numeric(&format_mib(idle_rss)),
                    active_label: group_numeric(&format_mib(active_rss)),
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

fn chart_scale_max(groups: &[PanelGroup], kind: PanelKind) -> f64 {
    match kind {
        PanelKind::Cpu => 100.0,
        PanelKind::Memory => {
            let max = groups
                .iter()
                .flat_map(|group| [group.idle_value, group.active_value])
                .fold(0.0f64, f64::max);
            if max.is_finite() && max > 0.0 {
                (max / 2000.0).ceil() * 2000.0
            } else {
                2000.0
            }
        }
    }
}

fn bar_top(value: f64, scale_max: f64, plot_height: f64, baseline: f64) -> f64 {
    let safe_value = sanitize_non_negative(value);
    if safe_value <= 0.0 {
        return baseline;
    }
    let scale = if scale_max.is_finite() && scale_max > 0.0 {
        scale_max
    } else {
        1.0
    };
    let raw_height = (safe_value / scale) * plot_height;
    let height = raw_height.clamp(3.0, plot_height);
    baseline - height
}

fn rounded_bar_path(x: f64, top: f64, width: f64, baseline: f64) -> String {
    let height = (baseline - top).max(0.0);
    let radius = 7.0_f64.min(height / 2.0).min(width / 2.0);
    format!(
        "M{x:.1} {baseline:.1}V{:.1}Q{x:.1} {top:.1} {:.1} {top:.1}H{:.1}Q{:.1} {top:.1} {:.1} {:.1}V{baseline:.1}Z",
        top + radius,
        x + radius,
        x + width - radius,
        x + width,
        x + width,
        top + radius
    )
}

fn render_framed_label(
    svg: &mut String,
    x: f64,
    y: f64,
    delay: f64,
    text: &str,
) {
    let escaped = xml_escape(text);
    let _ = writeln!(
        svg,
        r##"<text class="val" style="animation-delay:{delay:.2}s" x="{x:.1}" y="{y:.1}" text-anchor="middle" font-size="12.5" font-weight="700" fill="none" stroke="#141416" stroke-width="4" stroke-linejoin="round">{escaped}</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text class="val" style="animation-delay:{delay:.2}s" x="{x:.1}" y="{y:.1}" text-anchor="middle" font-size="12.5" font-weight="700" fill="#f2f2f4">{escaped}</text>"##
    );
}

#[allow(clippy::too_many_arguments)]
fn render_chart(
    svg: &mut String,
    plot_left: f64,
    plot_right: f64,
    tick_label_x: f64,
    kind: PanelKind,
    groups: &[PanelGroup],
) {
    let baseline = 484.0;
    let plot_top = 308.0;
    let plot_height = baseline - plot_top;
    let scale_max = chart_scale_max(groups, kind);
    for step in 1..=4 {
        let ratio = f64::from(step) / 4.0;
        let grid_y = baseline - plot_height * ratio;
        let _ = writeln!(
            svg,
            r##"<line x1="{plot_left:.0}" y1="{grid_y:.1}" x2="{plot_right:.0}" y2="{grid_y:.1}" stroke="#2a2a2e" stroke-width="1" stroke-dasharray="3 5"/>"##
        );
        let raw_tick = format_grouped_integer(scale_max * ratio);
        let tick_label = match kind {
            PanelKind::Cpu => format!("{raw_tick}%"),
            PanelKind::Memory => raw_tick,
        };
        let _ = writeln!(
            svg,
            r##"<text x="{tick_label_x:.0}" y="{:.1}" text-anchor="end" font-size="11.5" fill="#9a9aa3">{}</text>"##,
            grid_y + 4.0,
            xml_escape(&tick_label)
        );
    }
    let zero_label = match kind {
        PanelKind::Cpu => "0%",
        PanelKind::Memory => "0",
    };
    let _ = writeln!(
        svg,
        r##"<text x="{tick_label_x:.0}" y="488.0" text-anchor="end" font-size="11.5" fill="#9a9aa3">{zero_label}</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<line x1="{plot_left:.0}" y1="{baseline:.0}" x2="{plot_right:.0}" y2="{baseline:.0}" stroke="#4a4a50" stroke-width="1.2"/>"##
    );
    if groups.is_empty() {
        let center = (plot_left + plot_right) / 2.0;
        let _ = writeln!(
            svg,
            r##"<text x="{center:.1}" y="410.0" text-anchor="middle" font-size="12.5" fill="#9a9aa3">No data</text>"##
        );
        return;
    }
    let group_width = (plot_right - plot_left) / groups.len() as f64;
    let bar_width = ((group_width - 6.0) / 2.0).clamp(4.0, 42.0);
    let gap = 6.0_f64.min((group_width - bar_width).max(0.0));
    let pair_width = bar_width * 2.0 + gap;
    let center_for = |index: usize| plot_left + group_width * (index as f64 + 0.5);
    let positions = |index: usize| {
        let center = center_for(index);
        let idle_x = center - pair_width / 2.0;
        let active_x = idle_x + bar_width + gap;
        (center, idle_x, active_x)
    };
    for (index, group) in groups.iter().enumerate() {
        if group.active_value > 0.0 {
            let (_, _, active_x) = positions(index);
            let top = bar_top(group.active_value, scale_max, plot_height, baseline);
            let delay = 0.22 + index as f64 * 0.13;
            let _ = writeln!(
                svg,
                r##"<path class="bar" style="animation-delay:{delay:.2}s" d="{}" fill="#c4313c" opacity=".42" filter="url(#fGlow)"/>"##,
                rounded_bar_path(active_x, top, bar_width, baseline)
            );
        }
    }
    for (index, group) in groups.iter().enumerate() {
        let (_, idle_x, active_x) = positions(index);
        if group.idle_value > 0.0 {
            let top = bar_top(group.idle_value, scale_max, plot_height, baseline);
            let delay = 0.15 + index as f64 * 0.13;
            let _ = writeln!(
                svg,
                r##"<path class="bar" style="animation-delay:{delay:.2}s" d="{}" fill="url(#gIdle)"/>"##,
                rounded_bar_path(idle_x, top, bar_width, baseline)
            );
        }
        if group.active_value > 0.0 {
            let top = bar_top(group.active_value, scale_max, plot_height, baseline);
            let delay = 0.22 + index as f64 * 0.13;
            let _ = writeln!(
                svg,
                r##"<path class="bar" style="animation-delay:{delay:.2}s" d="{}" fill="url(#gActive)"/>"##,
                rounded_bar_path(active_x, top, bar_width, baseline)
            );
        }
    }
    for (index, group) in groups.iter().enumerate() {
        let (_, idle_x, active_x) = positions(index);
        let idle_top = bar_top(group.idle_value, scale_max, plot_height, baseline);
        let active_top = bar_top(group.active_value, scale_max, plot_height, baseline);
        render_framed_label(
            svg,
            idle_x + bar_width / 2.0,
            idle_top - 8.0,
            0.70 + index as f64 * 0.13,
            &group.idle_label,
        );
        render_framed_label(
            svg,
            active_x + bar_width / 2.0,
            active_top - 8.0,
            0.77 + index as f64 * 0.13,
            &group.active_label,
        );
    }
    for (index, group) in groups.iter().enumerate() {
        let center = center_for(index);
        let _ = writeln!(
            svg,
            r##"<text x="{center:.1}" y="508" text-anchor="middle" font-size="15" font-weight="700" fill="#d8d8dc">{}</text>"##,
            xml_escape(&group.label)
        );
    }
    let axis_center = (plot_left + plot_right) / 2.0;
    let _ = writeln!(
        svg,
        r##"<text x="{axis_center:.1}" y="527" text-anchor="middle" font-size="12" fill="#9a9aa3">instances running</text>"##
    );
}

fn describe_gpu(gpu_bytes: Option<u64>) -> (String, &'static str) {
    match gpu_bytes {
        Some(0) => ("0.0".to_string(), "None used"),
        Some(bytes) => (format_mib(bytes), "Reported"),
        None => ("n/a".to_string(), "n/a on this runner"),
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
    let version = if report.version.trim().is_empty() {
        "unknown".to_string()
    } else {
        report.version.trim().to_string()
    };
    let date = format_utc_date(report.generated_unix);
    let counts = report_counts(report);
    let counts_or = join_counts_or(&counts);
    let counts_and = join_counts_and(&counts);
    let subtitle = if counts.is_empty() {
        "Memory and CPU cost of running instances, idle and under load".to_string()
    } else {
        format!("Memory and CPU cost of running {counts_or} instances, idle and under load")
    };
    let primary = report.primary_result();
    let gpu_bytes = report.latest_gpu_memory_bytes();
    let (gpu_value, gpu_caption) = describe_gpu(gpu_bytes);
    let mut desc = format!(
        "Latest release {version}, measured {date} UTC with {counts_and} instances."
    );
    if !report.results.is_empty() {
        let memory = report
            .results
            .iter()
            .map(|result| {
                format!(
                    "{} vs {} MiB at {}",
                    format_mib(result.idle.rss_total_bytes),
                    format_mib(result.active.rss_total_bytes),
                    result.instances
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let cpu = report
            .results
            .iter()
            .map(|result| {
                format!(
                    "{} vs {} at {}",
                    format_percent(result.idle.cpu_percent_of_machine),
                    format_percent(result.active.cpu_percent_of_machine),
                    result.instances
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        desc.push_str(&format!(" Total memory, idle versus active load: {memory}."));
        desc.push_str(&format!(" Machine CPU load, idle versus active: {cpu}."));
    }
    if let Some(result) = primary {
        desc.push_str(&format!(
            " Per instance at {} instances: {} MiB idle, {} MiB active.",
            result.instances,
            format_mib(result.idle.rss_per_instance_bytes),
            format_mib(result.active.rss_per_instance_bytes)
        ));
    }
    let gpu_desc = match gpu_bytes {
        Some(bytes) => format!("{} MiB.", format_mib(bytes)),
        None => "n/a.".to_string(),
    };
    desc.push_str(&format!(" GPU memory: {gpu_desc}"));

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-labelledby="t d">"#
    );
    let _ = writeln!(svg, r#"<title id="t">NinoCut usage benchmark</title>"#);
    let _ = writeln!(svg, r#"<desc id="d">{}</desc>"#, xml_escape(&desc));
    svg.push_str(r##"<defs>
  <style>
    text{font-family:-apple-system, BlinkMacSystemFont, 'Segoe UI', 'Noto Sans', Helvetica, Arial, sans-serif}
    .num{font-variant-numeric:tabular-nums}
    .bar{transform-box:fill-box;transform-origin:50% 100%;animation:grow .9s cubic-bezier(.2,.8,.2,1) both}
    .val{animation:fade .5s ease-out both}
    @keyframes grow{from{transform:scaleY(0)}to{transform:scaleY(1)}}
    @keyframes fade{from{opacity:0}to{opacity:1}}
    @media (prefers-reduced-motion:reduce){.bar,.val{animation:none}}
  </style>
  <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#141416"/><stop offset="1" stop-color="#1f1f22"/></linearGradient>
  <radialGradient id="glowIce" cx="0" cy="0" r="1" gradientUnits="userSpaceOnUse" gradientTransform="translate(60 0) scale(520 360)"><stop offset="0" stop-color="#9a9aa4" stop-opacity=".14"/><stop offset="1" stop-color="#9a9aa4" stop-opacity="0"/></radialGradient>
  <radialGradient id="glowEmber" cx="0" cy="0" r="1" gradientUnits="userSpaceOnUse" gradientTransform="translate(900 556) scale(520 340)"><stop offset="0" stop-color="#b3202e" stop-opacity=".26"/><stop offset="1" stop-color="#b3202e" stop-opacity="0"/></radialGradient>
  <linearGradient id="gIdle" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#8a8a94"/><stop offset="1" stop-color="#4a4a52"/></linearGradient>
  <linearGradient id="gActive" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#d13a46"/><stop offset="1" stop-color="#8c1a26"/></linearGradient>
  <linearGradient id="ncAlu" x1="0%" y1="0%" x2="95%" y2="100%"><stop offset="0" stop-color="#A6A6B4"/><stop offset="0.3333333333333333" stop-color="#F3F4F7"/><stop offset="0.6666666666666666" stop-color="#FFFFFF"/><stop offset="1" stop-color="#DEDDE3"/></linearGradient>
  <linearGradient id="ncBlade" x1="0%" y1="0%" x2="95%" y2="100%"><stop offset="0" stop-color="#FF8261"/><stop offset="0.3333333333333333" stop-color="#FF4533"/><stop offset="0.6666666666666666" stop-color="#FF221B"/><stop offset="1" stop-color="#BF001B"/></linearGradient>
  <linearGradient id="ncBlade2" x1="0%" y1="0%" x2="95%" y2="100%"><stop offset="0" stop-color="#FF6042"/><stop offset="0.3333333333333333" stop-color="#FF3428"/><stop offset="0.6666666666666666" stop-color="#EB1620"/><stop offset="1" stop-color="#AC0A21"/></linearGradient>
  <linearGradient id="ncRim" x1="0%" y1="0%" x2="95%" y2="100%"><stop offset="0" stop-color="#FFE3BC"/><stop offset="0.5" stop-color="#FF9571"/><stop offset="1" stop-color="#FF3D28"/></linearGradient>
  <linearGradient id="ncEdge" x1="0%" y1="0%" x2="95%" y2="100%"><stop offset="0" stop-color="#FF5738"/><stop offset="0.5" stop-color="#A00619"/><stop offset="1" stop-color="#610315"/></linearGradient>
  <pattern id="dots" width="22" height="22" patternUnits="userSpaceOnUse"><circle cx="2" cy="2" r="1" fill="#9a9aa4"/></pattern>
  <linearGradient id="dotFade" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".9"/><stop offset=".35" stop-color="#fff" stop-opacity="0"/></linearGradient>
  <mask id="dotMask"><rect width="920" height="556" fill="url(#dotFade)"/></mask>
  <filter id="fGlow" filterUnits="userSpaceOnUse" x="0" y="0" width="920" height="556"><feGaussianBlur stdDeviation="9"/></filter>
  <clipPath id="card"><rect x="1" y="1" width="918" height="554" rx="20"/></clipPath>
</defs>

<g clip-path="url(#card)">
  <rect width="920" height="556" fill="url(#bg)"/>
  <rect width="920" height="556" fill="url(#glowIce)"/>
  <rect width="920" height="556" fill="url(#glowEmber)"/>
  <rect width="920" height="556" fill="url(#dots)" opacity=".13" mask="url(#dotMask)"/>
</g>
<rect x="1" y="1" width="918" height="554" rx="20" fill="none" stroke="#303035" stroke-width="1.2"/>

<!-- header -->
<!-- NinoCut logo mark -->
<g transform="translate(34 27) scale(0.36)">
  <g transform="translate(20 0) skewX(-11)">
    <path d="M0 21L31 63.42V104H0Z" fill="url(#ncAlu)" opacity="1"/>
    <path d="M0 21L31 63.42V81L0 33Z" fill="#666878" opacity="0.22"/>
    <path d="M0 104L31 100V104Z" fill="#858695" opacity="0.54"/>
    <path d="M0 21L1 24V102L0 104Z" fill="#FFFFFF" opacity="0.85"/>
    <g fill="#19191F"><rect x="4" y="44" width="6" height="7.5" rx="1.4"/><rect x="4" y="56" width="6" height="7.5" rx="1.4"/><rect x="4" y="68" width="6" height="7.5" rx="1.4"/><rect x="4" y="80" width="6" height="7.5" rx="1.4"/><rect x="4" y="92" width="6" height="7.5" rx="1.4"/></g>
  </g>
  <g transform="rotate(180 61 52)"><g transform="translate(20 0) skewX(-11)">
    <path d="M0 21L31 63.42V104H0Z" fill="url(#ncAlu)" opacity="1"/>
    <path d="M0 21L31 63.42V81L0 33Z" fill="#666878" opacity="0.22"/>
    <path d="M0 104L31 100V104Z" fill="#858695" opacity="0.54"/>
    <path d="M0 21L1 24V102L0 104Z" fill="#FFFFFF" opacity="0.85"/>
    <g fill="#19191F"><rect x="4" y="44" width="6" height="7.5" rx="1.4"/><rect x="4" y="56" width="6" height="7.5" rx="1.4"/><rect x="4" y="68" width="6" height="7.5" rx="1.4"/><rect x="4" y="80" width="6" height="7.5" rx="1.4"/><rect x="4" y="92" width="6" height="7.5" rx="1.4"/></g>
  </g></g>
  <path d="M13 0H53L77.1 44.8L43.4 56.4Z" fill="url(#ncBlade)" opacity="1"/>
  <path d="M13 0H53L51 3H18Z" fill="url(#ncRim)" opacity="1"/>
  <path d="M13 0L26 9L46 50L43.4 56.4Z" fill="url(#ncRim)" opacity="0.53"/>
  <path d="M43.4 56.4L46 50L77.1 44.8Z" fill="url(#ncEdge)" opacity="1"/>
  <path d="M77.1 44.8L51 3L53 0Z" fill="#940019" opacity="0.56"/>
  <path d="M45.2 59.8L78.9 48.2L109 104H69Z" fill="url(#ncBlade2)" opacity="1"/>
  <path d="M45.2 59.8L78.9 48.2L76 54Z" fill="url(#ncRim)" opacity="1"/>
  <path d="M78.9 48.2L109 104L98 96L76 54Z" fill="url(#ncEdge)" opacity="0.8"/>
  <path d="M69 104L98 96L109 104Z" fill="#810217" opacity="0.47"/>
  <path d="M45.2 59.8L51 65L69 104Z" fill="#FFB07D" opacity="0.67"/>
</g>
"##);
    let _ = writeln!(
        svg,
        r##"<text x="84" y="50" font-size="28" font-weight="800" fill="#f2f2f4" letter-spacing="-0.4">NinoCut usage benchmark</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="84" y="73" font-size="14" fill="#9a9aa3">{}</text>"##,
        xml_escape(&subtitle)
    );
    let _ = writeln!(
        svg,
        r##"<rect x="722" y="26" width="162" height="28" rx="14" fill="#1f1f23" stroke="#c4313c" stroke-opacity=".55"/>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="738" y="44.5" font-size="12.5" fill="#9a9aa3">Latest release</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="826" y="44.5" font-size="12.5" font-weight="700" fill="#ffffff">{}</text>"##,
        xml_escape(&version)
    );
    let _ = writeln!(
        svg,
        r##"<text x="884" y="74" text-anchor="end" font-size="12" fill="#9a9aa3">Measured {date} UTC</text>"##
    );

    let at_label = match primary {
        Some(result) => format!("At {} instances", result.instances),
        None => "No data".to_string(),
    };
    let (per_idle, per_active, cpu_idle, cpu_active) = match primary {
        Some(result) => (
            format_mib(result.idle.rss_per_instance_bytes),
            format_mib(result.active.rss_per_instance_bytes),
            percentage_number(result.idle.cpu_percent_of_machine),
            percentage_number(result.active.cpu_percent_of_machine),
        ),
        None => (
            "0.0".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
        ),
    };
    svg.push_str(r##"<!-- snapshot strip -->
<rect x="36" y="108" width="848" height="96" rx="16" fill="#ffffff" fill-opacity=".035" stroke="#303035"/>
"##);
    let _ = writeln!(
        svg,
        r##"<text x="60" y="136" font-size="15" font-weight="700" fill="#f2f2f4">{}</text>"##,
        xml_escape(&at_label)
    );
    svg.push_str(r##"<text x="60" y="158" font-size="12.5" fill="#9a9aa3">RAM is per instance.</text>
<text x="60" y="176" font-size="12.5" fill="#9a9aa3">CPU is for the whole machine.</text>
<line x1="262" y1="124" x2="262" y2="188" stroke="#303035"/>
<line x1="506" y1="124" x2="506" y2="188" stroke="#303035"/>
<line x1="750" y1="124" x2="750" y2="188" stroke="#303035"/>
"##);
    let _ = writeln!(
        svg,
        r##"<text x="286" y="132" font-size="12.5" fill="#9a9aa3">RAM per instance</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="286" y="166" font-size="26" font-weight="700" fill="#b4b4bc" class="num">{per_idle}<tspan font-size="13" font-weight="600" dx="5">MiB</tspan></text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="392" y="166" font-size="26" font-weight="700" fill="#ee5a60" class="num">{per_active}<tspan font-size="13" font-weight="600" dx="5">MiB</tspan></text>"##
    );
    svg.push_str(r##"<text x="286" y="186" font-size="12.5" font-weight="600" fill="#b4b4bc">Idle</text>
<text x="392" y="186" font-size="12.5" font-weight="600" fill="#ee5a60">Active load</text>
"##);
    let _ = writeln!(
        svg,
        r##"<text x="530" y="132" font-size="12.5" fill="#9a9aa3">CPU load, whole machine</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="530" y="166" font-size="26" font-weight="700" fill="#b4b4bc" class="num">{cpu_idle}<tspan font-size="13" font-weight="600" dx="1">%</tspan></text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="636" y="166" font-size="26" font-weight="700" fill="#ee5a60" class="num">{cpu_active}<tspan font-size="13" font-weight="600" dx="1">%</tspan></text>"##
    );
    svg.push_str(r##"<text x="530" y="186" font-size="12.5" font-weight="600" fill="#b4b4bc">Idle</text>
<text x="636" y="186" font-size="12.5" font-weight="600" fill="#ee5a60">Active load</text>
"##);
    let _ = writeln!(
        svg,
        r##"<text x="774" y="132" font-size="12.5" fill="#9a9aa3">GPU memory</text>"##
    );
    let gpu_markup = match gpu_bytes {
        Some(_) => format!(
            r#"{}<tspan font-size="13" font-weight="600" dx="5">MiB</tspan>"#,
            xml_escape(&gpu_value)
        ),
        None => xml_escape(&gpu_value),
    };
    let _ = writeln!(
        svg,
        r##"<text x="774" y="166" font-size="26" font-weight="700" fill="#f2f2f4" class="num">{gpu_markup}</text>"##
    );
    let _ = writeln!(
        svg,
        r##"<text x="774" y="186" font-size="12.5" fill="#9a9aa3">{}</text>"##,
        xml_escape(gpu_caption)
    );

    svg.push_str(r##"<!-- charts -->
<g>
  <circle cx="730" cy="245" r="5" fill="url(#gIdle)"/>
  <text x="742" y="250" font-size="13" fill="#d8d8dc">Idle</text>
  <circle cx="796" cy="245" r="5" fill="url(#gActive)"/>
  <text x="808" y="250" font-size="13" fill="#d8d8dc">Active load</text>
</g>
<line x1="460" y1="238" x2="460" y2="533" stroke="#303035"/>
"##);
    svg.push_str(r##"<text x="36" y="250" font-size="18" font-weight="700" fill="#f2f2f4">Memory</text>
<text x="36" y="270" font-size="12.5" fill="#9a9aa3">Total RAM (RSS) across all instances, in MiB</text>
"##);
    let memory_groups = panel_groups(report, PanelKind::Memory);
    render_chart(&mut svg, 92.0, 444.0, 82.0, PanelKind::Memory, &memory_groups);
    svg.push_str(r##"<text x="484" y="250" font-size="18" font-weight="700" fill="#f2f2f4">CPU load</text>
<text x="484" y="270" font-size="12.5" fill="#9a9aa3">Share of the whole machine, in %</text>
"##);
    let cpu_groups = panel_groups(report, PanelKind::Cpu);
    render_chart(&mut svg, 532.0, 884.0, 522.0, PanelKind::Cpu, &cpu_groups);
    svg.push_str("</svg>
");
    svg
}

#[cfg(test)]
mod tests {
    use super::{
        aggregate_measurement, format_grouped_integer, format_mib, format_percent,
        format_utc_date, group_numeric, render_usage_svg, xml_escape, CountResult,
        MeasurementSample, RunnerInfo, UsageBenchmarkReport, UsageMeasurement,
        USAGE_BENCHMARK_SCHEMA,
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
        assert_eq!(group_numeric("1520.6"), "1,520.6");
        assert_eq!(group_numeric("86.5"), "86.5");
        assert_eq!(format_grouped_integer(8000.0), "8,000");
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
        assert!(svg.contains(r#"width="920" height="556""#));
        assert!(svg.contains("#141416"));
        assert!(svg.contains("Latest release"));
        assert!(svg.contains(">v1.2.3<"));
        assert!(svg.contains("Memory"));
        assert!(svg.contains("Total RAM (RSS) across all instances, in MiB"));
        assert!(svg.contains("CPU load"));
        assert!(svg.contains("Share of the whole machine, in %"));
        assert!(svg.contains(">10<"));
        assert!(svg.contains(">50<"));
        assert!(svg.contains(">100<"));
        assert!(svg.contains("Idle"));
        assert!(svg.contains("Active load"));
        assert!(svg.contains("Measured 2023-11-14 UTC"));
        assert!(svg.contains("At 100 instances"));
        assert!(svg.contains("RAM per instance"));
        assert!(svg.contains("GPU memory"));
        assert!(svg.contains("n/a on this runner"));
        assert!(svg.contains("@keyframes grow"));
        assert!(svg.contains("animation-delay:0.70s"));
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
        assert!(svg.contains("GPU memory"));
        assert!(svg.contains("n/a on this runner"));
    }
}
