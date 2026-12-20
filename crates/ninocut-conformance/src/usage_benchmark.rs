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

fn describe_gpu(gpu_bytes: Option<u64>) -> (String, &'static str) {
    match gpu_bytes {
        Some(0) => ("0.0".to_string(), "None used"),
        Some(bytes) => (format_mib(bytes), "Reported"),
        None => ("n/a".to_string(), "n/a on this runner"),
    }
}

const USAGE_SVG_DEFS: &str = r###"<defs>
    <style>
      text {
        font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI',
                     'Noto Sans', Helvetica, Arial, sans-serif;
        font-variant-numeric: tabular-nums;
        text-rendering: geometricPrecision;
      }

      .white { fill: #F3F4F7; }
      .muted { fill: #999BAA; }
      .silver { fill: #E1E2EB; }
      .red { fill: #FF5943; }

      .eyebrow {
        font-size: 10px;
        font-weight: 750;
        letter-spacing: 1.5px;
      }

      .section {
        font-size: 19px;
        font-weight: 800;
        letter-spacing: -.5px;
      }

      .small {
        font-size: 12px;
        font-weight: 500;
      }

      .tick {
        font-size: 10.5px;
        font-weight: 500;
        fill: #888A9A;
      }

      .metric {
        font-size: 29px;
        font-weight: 800;
        letter-spacing: -1px;
      }

      .unit {
        font-size: 13px;
        font-weight: 650;
        letter-spacing: 0;
      }

      .value {
        font-size: 12.5px;
        font-weight: 750;
        text-anchor: end;
      }

      .count {
        font-size: 19px;
        font-weight: 800;
        letter-spacing: -.5px;
        text-anchor: middle;
        fill: #F3F4F7;
      }

      .bar {
        transform-box: fill-box;
        transform-origin: left center;
        animation: reveal .85s cubic-bezier(.18,.78,.24,1) both;
      }

      .appear {
        animation: appear .5s ease-out both;
      }

      .row1 { animation-delay: .12s; }
      .row2 { animation-delay: .25s; }
      .row3 { animation-delay: .38s; }

      @keyframes reveal {
        from { transform: scaleX(0); }
        to { transform: scaleX(1); }
      }

      @keyframes appear {
        from { opacity: 0; }
        to { opacity: 1; }
      }

      @media (prefers-reduced-motion: reduce) {
        .bar, .appear { animation: none; }
      }
    </style>

    <!-- Original NinoCut material palette -->
    <linearGradient id="ncAlu" x1="0%" y1="0%" x2="95%" y2="100%">
      <stop offset="0" stop-color="#A6A6B4"/>
      <stop offset=".3333" stop-color="#F3F4F7"/>
      <stop offset=".6667" stop-color="#FFFFFF"/>
      <stop offset="1" stop-color="#DEDDE3"/>
    </linearGradient>

    <linearGradient id="ncBlade" x1="0%" y1="0%" x2="95%" y2="100%">
      <stop offset="0" stop-color="#FF8261"/>
      <stop offset=".3333" stop-color="#FF4533"/>
      <stop offset=".6667" stop-color="#FF221B"/>
      <stop offset="1" stop-color="#BF001B"/>
    </linearGradient>

    <linearGradient id="ncBlade2" x1="0%" y1="0%" x2="95%" y2="100%">
      <stop offset="0" stop-color="#FF6042"/>
      <stop offset=".3333" stop-color="#FF3428"/>
      <stop offset=".6667" stop-color="#EB1620"/>
      <stop offset="1" stop-color="#AC0A21"/>
    </linearGradient>

    <linearGradient id="ncRim" x1="0%" y1="0%" x2="95%" y2="100%">
      <stop offset="0" stop-color="#FFE3BC"/>
      <stop offset=".5" stop-color="#FF9571"/>
      <stop offset="1" stop-color="#FF3D28"/>
    </linearGradient>

    <linearGradient id="ncEdge" x1="0%" y1="0%" x2="95%" y2="100%">
      <stop offset="0" stop-color="#FF5738"/>
      <stop offset=".5" stop-color="#A00619"/>
      <stop offset="1" stop-color="#610315"/>
    </linearGradient>

    <!-- Graphite enclosure -->
    <linearGradient id="background" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#1B1B23"/>
      <stop offset=".45" stop-color="#111117"/>
      <stop offset="1" stop-color="#15151C"/>
    </linearGradient>

    <linearGradient id="frame" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#555563"/>
      <stop offset=".35" stop-color="#30303C"/>
      <stop offset=".72" stop-color="#252530"/>
      <stop offset="1" stop-color="#663035"/>
    </linearGradient>

    <linearGradient id="panel" x1="0" y1="0" x2=".9" y2="1">
      <stop offset="0" stop-color="#24242E"/>
      <stop offset="1" stop-color="#191920"/>
    </linearGradient>

    <linearGradient id="chartPanel" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#1D1D26"/>
      <stop offset="1" stop-color="#16161D"/>
    </linearGradient>

    <linearGradient id="silverBar" x1="0" y1="0" x2=".9" y2="1">
      <stop offset="0" stop-color="#B1B2C1"/>
      <stop offset=".36" stop-color="#F3F4F7"/>
      <stop offset=".7" stop-color="#FFFFFF"/>
      <stop offset="1" stop-color="#AFB0C0"/>
    </linearGradient>

    <linearGradient id="activeBar" x1="0" y1="0" x2="1" y2=".35">
      <stop offset="0" stop-color="#FF7958"/>
      <stop offset=".33" stop-color="#FF4933"/>
      <stop offset=".72" stop-color="#FF241D"/>
      <stop offset="1" stop-color="#C40720"/>
    </linearGradient>

    <linearGradient id="activeText" x1="0" y1="0" x2=".85" y2="1">
      <stop offset="0" stop-color="#FF9A78"/>
      <stop offset=".55" stop-color="#FF5941"/>
      <stop offset="1" stop-color="#FF3229"/>
    </linearGradient>

    <linearGradient id="accentLine">
      <stop offset="0" stop-color="#FF8970"/>
      <stop offset=".35" stop-color="#FF3828"/>
      <stop offset="1" stop-color="#B70521" stop-opacity="0"/>
    </linearGradient>

    <linearGradient id="headerFade">
      <stop offset="0" stop-color="#FF3428" stop-opacity="0"/>
      <stop offset="1" stop-color="#FF3428" stop-opacity=".08"/>
    </linearGradient>

    <radialGradient id="redAura" cx=".85" cy=".1" r=".75">
      <stop offset="0" stop-color="#FF3026" stop-opacity=".15"/>
      <stop offset=".55" stop-color="#BF001B" stop-opacity=".045"/>
      <stop offset="1" stop-color="#BF001B" stop-opacity="0"/>
    </radialGradient>

    <radialGradient id="iceAura" cx=".08" cy=".02" r=".75">
      <stop offset="0" stop-color="#D8D9F1" stop-opacity=".09"/>
      <stop offset="1" stop-color="#D8D9F1" stop-opacity="0"/>
    </radialGradient>

    <pattern id="gridTexture" width="24" height="24"
             patternUnits="userSpaceOnUse">
      <circle cx="1" cy="1" r=".7" fill="#C4C4D5" opacity=".1"/>
    </pattern>

    <pattern id="filmStrip" width="15" height="8"
             patternUnits="userSpaceOnUse">
      <rect x="2" y="1" width="8" height="5" rx="1.2"
            fill="#A6A6B4"/>
    </pattern>

    <filter id="redGlow" x="-30%" y="-150%" width="160%" height="400%">
      <feGaussianBlur stdDeviation="4"/>
    </filter>

    <filter id="logoGlow" x="-60%" y="-60%" width="220%" height="220%">
      <feGaussianBlur stdDeviation="6"/>
    </filter>

    <clipPath id="outerClip">
      <rect x="1" y="1" width="918" height="554" rx="22"/>
    </clipPath>

    <clipPath id="snapshotClip">
      <path d="M44 106H886V197L874 209H32V118Z"/>
    </clipPath>

    <!-- Original film-strip element -->
    <g id="filmSide" transform="translate(20 0) skewX(-11)">
      <path d="M0 21L31 63.42V104H0Z" fill="url(#ncAlu)"/>
      <path d="M0 21L31 63.42V81L0 33Z"
            fill="#666878" opacity=".22"/>
      <path d="M0 104L31 100V104Z"
            fill="#858695" opacity=".54"/>
      <path d="M0 21L1 24V102L0 104Z"
            fill="#FFFFFF" opacity=".85"/>
      <g fill="#19191F">
        <rect x="4" y="44" width="6" height="7.5" rx="1.4"/>
        <rect x="4" y="56" width="6" height="7.5" rx="1.4"/>
        <rect x="4" y="68" width="6" height="7.5" rx="1.4"/>
        <rect x="4" y="80" width="6" height="7.5" rx="1.4"/>
        <rect x="4" y="92" width="6" height="7.5" rx="1.4"/>
      </g>
    </g>

    <!-- Original NinoCut logo -->
    <g id="ninoLogo">
      <use xlink:href="#filmSide"/>
      <use xlink:href="#filmSide" transform="rotate(180 61 52)"/>

      <path d="M13 0H53L77.1 44.8L43.4 56.4Z"
            fill="url(#ncBlade)"/>
      <path d="M13 0H53L51 3H18Z"
            fill="url(#ncRim)"/>
      <path d="M13 0L26 9L46 50L43.4 56.4Z"
            fill="url(#ncRim)" opacity=".53"/>
      <path d="M43.4 56.4L46 50L77.1 44.8Z"
            fill="url(#ncEdge)"/>
      <path d="M77.1 44.8L51 3L53 0Z"
            fill="#940019" opacity=".56"/>

      <path d="M45.2 59.8L78.9 48.2L109 104H69Z"
            fill="url(#ncBlade2)"/>
      <path d="M45.2 59.8L78.9 48.2L76 54Z"
            fill="url(#ncRim)"/>
      <path d="M78.9 48.2L109 104L98 96L76 54Z"
            fill="url(#ncEdge)" opacity=".8"/>
      <path d="M69 104L98 96L109 104Z"
            fill="#810217" opacity=".47"/>
      <path d="M45.2 59.8L51 65L69 104Z"
            fill="#FFB07D" opacity=".67"/>
    </g>

    <!-- Branded section markers -->
    <g id="bladeMarker">
      <path d="M0 0H6L13 13H7Z" fill="url(#ncBlade)"/>
      <path d="M8 0H12L19 13H15Z" fill="url(#ncAlu)"/>
      <path d="M0 0H6L5 1H1Z" fill="url(#ncRim)"/>
    </g>

    <!-- Chart tracks -->
    <g id="tracks">
      <rect width="260" height="12" rx="2" fill="#2A2A35"/>
      <rect y="21" width="260" height="12" rx="2" fill="#2A2A35"/>
      <path d="M0 0H260M0 21H260"
            fill="none" stroke="#FFFFFF" stroke-opacity=".035"/>
    </g>

    <!-- Small film-inspired instance badge -->
    <g id="instanceBadge">
      <path d="M5 0H39V37L34 42H0V5Z"
            fill="#252530" stroke="#383846"/>
      <path d="M5 0H18" stroke="#757687" stroke-width="1"/>
      <path d="M23 42H34L39 37" stroke="#4C4D5E" fill="none"/>
    </g>

    <!-- Reusable chart layout -->
    <g id="chartBase">
      <path d="M10 0H422V276L412 286H0V10Z"
            fill="url(#chartPanel)" stroke="#30303D"/>
      <path d="M10 .5H160" stroke="url(#accentLine)" stroke-width="1.5"/>
      <path d="M1 10L10 1" stroke="#FF5840" stroke-width="1.5"/>

      <path d="M16 58H406" stroke="#30303B"/>

      <g stroke="#373744" stroke-width="1" stroke-dasharray="2 5">
        <path d="M75 82V256"/>
        <path d="M140 82V256"/>
        <path d="M205 82V256"/>
        <path d="M270 82V256"/>
        <path d="M335 82V256"/>
      </g>

      <g stroke="#2A2A35">
        <path d="M16 137H406"/>
        <path d="M16 199H406"/>
      </g>

      <use xlink:href="#tracks" x="75" y="91"/>
      <use xlink:href="#tracks" x="75" y="153"/>
      <use xlink:href="#tracks" x="75" y="215"/>

      <use xlink:href="#instanceBadge" x="17" y="86"/>
      <use xlink:href="#instanceBadge" x="17" y="148"/>
      <use xlink:href="#instanceBadge" x="17" y="210"/>


      <text x="36.5" y="75" text-anchor="middle"
            font-size="8.5" font-weight="700"
            letter-spacing=".6" fill="#9294A4">APPS</text>

      <path d="M17 264H405" stroke="#30303C"/>
      <path d="M17 264H49" stroke="#FF4D36" stroke-width="1.5"/>
    </g>
  </defs>"###;

const USAGE_SVG_BACKGROUND: &str = r###"  <!-- =========================================================
       BACKGROUND
       ========================================================= -->
  <g clip-path="url(#outerClip)">
    <rect width="920" height="556" fill="url(#background)"/>
    <rect width="920" height="556" fill="url(#iceAura)"/>
    <rect width="920" height="300" fill="url(#redAura)"/>
    <rect width="920" height="556" fill="url(#gridTexture)" opacity=".48"/>

    <!-- Oversized angular blade reflections -->
    <path d="M620 -35H750L828 108H698Z"
          fill="url(#headerFade)" opacity=".65"/>
    <path d="M783 -35H817L894 108H860Z"
          fill="#FF3729" opacity=".035"/>
    <path d="M842 -35H855L932 108H919Z"
          fill="#FF8060" opacity=".04"/>

    <path d="M680 -20L755 119"
          stroke="#FF7052" stroke-opacity=".08"/>
    <path d="M710 -20L785 119"
          stroke="#FF7052" stroke-opacity=".08"/>

    <!-- Lower film-strip detail -->
    <rect x="31" y="537" width="858" height="8"
          fill="url(#filmStrip)" opacity=".105"/>
    <path d="M32 532H888" stroke="#FFFFFF" stroke-opacity=".035"/>

    <!-- Top metallic cut -->
    <path d="M30 1H253L245 4H22Z"
          fill="url(#ncAlu)" opacity=".28"/>
    <path d="M257 1H390L382 4H249Z"
          fill="url(#ncBlade)" opacity=".8"/>
  </g>

  <rect x="1" y="1" width="918" height="554" rx="22"
        fill="none" stroke="url(#frame)" stroke-width="1.5"/>"###;

const USAGE_SVG_SNAPSHOT_PANEL: &str = r###"  <g>
    <path d="M44 106H886V197L874 209H32V118Z"
          fill="url(#panel)" stroke="#3B3B49"/>

    <g clip-path="url(#snapshotClip)">
      <!-- Angular brand panel -->
      <path d="M30 104H241L220 211H30Z"
            fill="#292A35"/>

      <path d="M32 106H232L212 209H32Z"
            fill="#FFFFFF" opacity=".017"/>

      <path d="M239 106H244L224 209H219Z"
            fill="url(#ncBlade)"/>
      <path d="M245 106H247L227 209H225Z"
            fill="url(#ncRim)" opacity=".32"/>

      <!-- Film perforations -->
      <g fill="#111119" opacity=".65" transform="translate(41 117)">
        <rect width="6" height="8" rx="1.3"/>
        <rect y="13" width="6" height="8" rx="1.3"/>
        <rect y="26" width="6" height="8" rx="1.3"/>
        <rect y="39" width="6" height="8" rx="1.3"/>
        <rect y="52" width="6" height="8" rx="1.3"/>
        <rect y="65" width="6" height="8" rx="1.3"/>
      </g>

      <path d="M488 119L473 196M730 119L715 196"
            stroke="#41414F" stroke-width="1.2"/>

      <path d="M489 119L474 196M731 119L716 196"
            stroke="#FFFFFF" stroke-opacity=".035"/>

      <path d="M761 105H888V209H818Z"
            fill="#FFFFFF" opacity=".015"/>

      <path d="M44 106H886" stroke="#FFFFFF" stroke-opacity=".13"/>
      <path d="M32 208H874" stroke="#000000" stroke-opacity=".3"/>
    </g>"###;

const USAGE_SVG_SIGNATURE: &str = r###"  <!-- =========================================================
       SIGNATURE BLADE DETAIL
       ========================================================= -->
  <g transform="translate(438 535)">
    <path d="M0 0H15L20 9H5Z" fill="url(#ncAlu)" opacity=".55"/>
    <path d="M18 0H33L38 9H23Z" fill="url(#ncBlade)"/>
    <path d="M18 0H33L32 1H19Z" fill="url(#ncRim)"/>
    <path d="M36 0H41L46 9H41Z" fill="url(#ncBlade2)" opacity=".65"/>
  </g>"###;

fn number3(value: f64) -> String {
    let mut formatted = format!("{value:.3}");
    while formatted.ends_with('0') {
        formatted.pop();
    }
    if formatted.ends_with('.') {
        formatted.pop();
    }
    if formatted == "-0" {
        formatted = "0".to_string();
    }
    formatted
}

fn memory_group_value(value: f64, scale_max: f64) -> f64 {
    let safe_scale = if scale_max.is_finite() && scale_max > 0.0 {
        scale_max
    } else {
        1.0
    };
    (sanitize_non_negative(value) / safe_scale * 260.0).clamp(0.0, 260.0)
}

fn write_skewed_bar(
    svg: &mut String,
    top: f64,
    width: f64,
    fill: &str,
    opacity: Option<f64>,
    filter: Option<&str>,
) {
    if width <= 0.0 {
        return;
    }
    let height = 12.0;
    let end = 75.0 + width;
    if width < 3.0 {
        let _ = writeln!(
            svg,
            r##"      <rect x="75" y="{}" width="{}" height="12" fill="{fill}"/>"##,
            number3(top),
            number3(width.max(1.3))
        );
        return;
    }
    let skew = 2.328_f64.min(width - 0.5);
    let bottom_end = (end - skew).max(75.0);
    let opacity_attr = opacity.map_or_else(String::new, |value| format!(" opacity=\"{value}\""));
    let filter_attr = filter.map_or_else(String::new, |value| format!(" filter=\"url(#{value})\""));
    let _ = writeln!(
        svg,
        r##"      <path d="M75 {}H{}L{} {}H75Z" fill="{fill}"{opacity_attr}{filter_attr}/>"##,
        number3(top),
        number3(end),
        number3(bottom_end),
        number3(top + height)
    );
}

fn render_bar_rows(
    svg: &mut String,
    kind: PanelKind,
    groups: &[PanelGroup],
    empty: bool,
) {
    let scale_max = chart_scale_max(groups, kind);
    let rows = [(91.0, 112.0), (153.0, 174.0), (215.0, 236.0)];
    for (index, group) in groups.iter().take(3).enumerate() {
        let (idle_y, active_y) = rows[index];
        let row_class = format!("row{}", index + 1);
        let delay = 0.55 + index as f64 * 0.13;
        let idle_width = memory_group_value(group.idle_value, scale_max);
        let active_width = memory_group_value(group.active_value, scale_max);
        let _ = writeln!(
            svg,
            r##"    <g class="bar {row_class}">"##
        );
        match kind {
            PanelKind::Memory => {
                write_skewed_bar(svg, idle_y, idle_width, "url(#silverBar)", None, None);
                if idle_width > 3.0 {
                    let end = 75.0 + idle_width;
                    let skew = 2.328_f64.min(idle_width - 0.5);
                    let _ = writeln!(
                        svg,
                        r##"      <path d="M75 {}H{}L{} {}H75Z" fill="#FFFFFF" opacity=".7"/>"##,
                        number3(idle_y),
                        number3(end),
                        number3(end - 0.428),
                        number3(idle_y + 2.0)
                    );
                    if idle_width > 12.0 {
                        let _ = writeln!(
                            svg,
                            r##"      <path d="M{} {}L{} {}H{}Z" fill="#8A8B9B" opacity=".6"/>"##,
                            number3(end),
                            number3(idle_y),
                            number3(end - skew),
                            number3(idle_y + 12.0),
                            number3((end - skew - 4.0).max(75.0))
                        );
                    }
                }
            }
            PanelKind::Cpu => {
                if idle_width > 0.0 {
                    let _ = writeln!(
                        svg,
                        r##"      <rect x="75" y="{}" width="{}" height="12" fill="url(#silverBar)"/>"##,
                        number3(idle_y),
                        number3(idle_width.max(1.3))
                    );
                    if idle_width >= 4.6 {
                        let end = 75.0 + idle_width;
                        let _ = writeln!(
                            svg,
                            r##"      <path d="M75 {}H{}V{}H75Z" fill="#FFFFFF" opacity=".7"/>"##,
                            number3(idle_y),
                            number3(end),
                            number3(idle_y + 2.0)
                        );
                    }
                }
            }
        }
        let _ = writeln!(svg, "    </g>");

        let _ = writeln!(svg, r##"    <g class="bar {row_class}">"##);
        if active_width > 0.0 {
            write_skewed_bar(
                svg,
                active_y,
                active_width,
                "#FF271F",
                Some(0.22),
                Some("redGlow"),
            );
        }
        match kind {
            PanelKind::Memory => {
                write_skewed_bar(svg, active_y, active_width, "url(#activeBar)", None, None);
            }
            PanelKind::Cpu => {
                write_skewed_bar(svg, active_y, active_width, "url(#activeBar)", None, None);
            }
        }
        if active_width > 3.0 {
            let end = 75.0 + active_width;
            let skew = 2.328_f64.min(active_width - 0.5);
            let _ = writeln!(
                svg,
                r##"      <path d="M75 {}H{}L{} {}H75Z" fill="url(#ncRim)" opacity=".8"/>"##,
                number3(active_y),
                number3(end),
                number3(end - 0.428),
                number3(active_y + 2.0)
            );
            let _ = writeln!(
                svg,
                r##"      <path d="M{} {}L{} {}H{}Z" fill="url(#ncEdge)" opacity=".8"/>"##,
                number3(end),
                number3(active_y),
                number3(end - skew),
                number3(active_y + 12.0),
                number3((end - skew - 4.8).max(75.0))
            );
        }
        let _ = writeln!(svg, "    </g>");

        let _ = writeln!(
            svg,
            r##"    <g class="appear" style="animation-delay:{delay:.2}s">"##
        );
        let _ = writeln!(
            svg,
            r##"      <text x="405" y="{}" class="value silver">{}</text>"##,
            number3(idle_y + 11.0),
            xml_escape(&group.idle_label)
        );
        let _ = writeln!(
            svg,
            r##"      <text x="405" y="{}" class="value red">{}</text>"##,
            number3(active_y + 11.0),
            xml_escape(&group.active_label)
        );
        let _ = writeln!(svg, "    </g>");
    }
    svg.push_str("    <g class=\"count\">\n");
    for (index, group) in groups.iter().take(3).enumerate() {
        let label_y = rows[index].0 + 23.0;
        let _ = writeln!(
            svg,
            r##"      <text x="36.5" y="{}">{}</text>"##,
            number3(label_y),
            xml_escape(&group.label)
        );
    }
    svg.push_str("    </g>\n");
    if empty || groups.is_empty() {
        let _ = writeln!(
            svg,
            r##"    <text x="215" y="182" text-anchor="middle" font-size="13" fill="#999BAA">No data</text>"##
        );
    }
}

fn render_new_chart_block(
    svg: &mut String,
    kind: PanelKind,
    groups: &[PanelGroup],
    empty: bool,
) {
    let (translate_x, title, subtitle, unit) = match kind {
        PanelKind::Memory => (
            32.0,
            "Memory",
            "Total RAM (RSS) across all instances",
            "MiB",
        ),
        PanelKind::Cpu => (
            466.0,
            "CPU load",
            "Share of total machine capacity",
            "%",
        ),
    };
    let _ = writeln!(
        svg,
        r##"  <g transform="translate({} 231)">"##,
        number3(translate_x)
    );
    svg.push_str(r##"    <use xlink:href="#chartBase"/>
    <use xlink:href="#bladeMarker" x="17" y="18"/>
"##);
    let _ = writeln!(
        svg,
        r##"    <text x="44" y="31" class="section white">{title}</text>"##
    );
    let _ = writeln!(
        svg,
        r##"    <text x="17" y="49" class="small muted">{subtitle}</text>"##
    );
    let _ = writeln!(
        svg,
        r##"    <path d="M362 15H406L402 36H358Z" fill="#292A35" stroke="#424350"/>"##
    );
    let _ = writeln!(
        svg,
        r##"    <text x="382" y="29" text-anchor="middle" font-size="11" font-weight="700" fill="#DADBE4">{unit}</text>"##
    );
    let scale_max = chart_scale_max(groups, kind);
    svg.push_str(r##"    <g class="tick" text-anchor="middle">"##);
    svg.push('\n');
    for step in 0..=4 {
        let ratio = step as f64 / 4.0;
        let x = 75.0 + 65.0 * step as f64;
        let tick = match kind {
            PanelKind::Cpu => format!("{}%", format_grouped_integer(scale_max * ratio)),
            PanelKind::Memory => format_grouped_integer(scale_max * ratio),
        };
        let _ = writeln!(
            svg,
            r##"      <text x="{}" y="75">{}</text>"##,
            number3(x),
            xml_escape(&tick)
        );
    }
    render_bar_rows(svg, kind, groups, empty);
    svg.push_str(r##"    <g transform="translate(17 271)">
      <path d="M0 0H13L11.5 8H-1.5Z" fill="url(#ncAlu)"/>
      <text x="20" y="8" font-size="11" class="silver">Idle</text>

      <path d="M62 0H75L73.5 8H60.5Z" fill="url(#ncBlade)"/>
      <text x="82" y="8" font-size="11" class="silver">Active load</text>

      <text x="388" y="8" text-anchor="end"
            font-size="10.5" class="muted">Instances running</text>
    </g>
  </g>
"##);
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
    let counts_and = join_counts_and(&counts);
    let subtitle = if counts.is_empty() {
        "Memory and CPU usage across instances".to_string()
    } else {
        format!("Memory and CPU usage across {counts_and} instances")
    };
    let primary = report.primary_result();
    let gpu_bytes = report.latest_gpu_memory_bytes();
    let (gpu_value, gpu_caption) = describe_gpu(gpu_bytes);
    let mut desc = if counts.is_empty() {
        format!("Latest release {version}, measured {date} UTC.")
    } else {
        format!("Latest release {version}, measured {date} UTC with {counts_and} instances.")
    };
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
        desc.push_str(&format!(" Total memory idle versus active: {memory}."));
        desc.push_str(&format!(" Machine CPU load idle versus active: {cpu}."));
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
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-labelledby="t d">"#
    );
    let _ = writeln!(svg, r#"  <title id="t">NinoCut — Usage Benchmark</title>"#);
    let _ = writeln!(svg, r#"  <desc id="d">{}</desc>"#, xml_escape(&desc));
    svg.push_str(USAGE_SVG_DEFS);
    svg.push_str("\n\n");
    svg.push_str(USAGE_SVG_BACKGROUND);
    svg.push_str("\n\n");
    svg.push_str(r##"  <!-- =========================================================
       HEADER
       ========================================================= -->
  <g>
    <ellipse cx="64" cy="51" rx="27" ry="22"
             fill="#FF2C20" opacity=".12" filter="url(#logoGlow)"/>

    <use xlink:href="#ninoLogo"
         transform="translate(32 23) scale(.535)"/>

    <text x="111" y="51" font-size="31" font-weight="900"
          letter-spacing="-1.4" font-style="italic"
          fill="url(#ncAlu)">Nino<tspan fill="url(#activeText)">Cut</tspan></text>

    <path d="M248 27L242 56"
          stroke="#50505F" stroke-width="1.5"/>

    <text x="263" y="50" class="white"
          font-size="25" font-weight="750"
          letter-spacing="-.75">Usage benchmark</text>

    <text x="112" y="74" class="muted" font-size="13">
"##);
    let _ = writeln!(svg, "      {}", xml_escape(&subtitle));
    svg.push_str(r##"    </text>

    <!-- Release badge -->
    <path d="M720 24H888L882 53H714Z"
          fill="#301B22" stroke="#85302F"/>
    <path d="M720 24H888L887 26H720Z"
          fill="url(#ncRim)" opacity=".65"/>
    <path d="M720 24H725L719 53H714Z"
          fill="url(#ncBlade)"/>

    <text x="737" y="42.5" font-size="10.5"
          font-weight="700" letter-spacing=".7"
          fill="#E9B7B1">LATEST RELEASE</text>
    <text x="871" y="43" text-anchor="end"
          font-size="13.5" font-weight="800"
          fill="#FFFFFF">"##);
    let _ = write!(svg, "{}", xml_escape(&version));
    svg.push_str(r##"</text>

    <text x="886" y="74" text-anchor="end"
          font-size="11.5" fill="#A2A3B1">Measured "##);
    let _ = write!(svg, "{}", xml_escape(&date));
    svg.push_str(r##" UTC</text>
  </g>

  <!-- =========================================================
       100 INSTANCE SNAPSHOT
       ========================================================= -->
"##);
    svg.push_str(USAGE_SVG_SNAPSHOT_PANEL);
    svg.push_str("\n\n");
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
    let count_text = primary
        .map_or_else(|| "0".to_string(), |result| result.instances.to_string());
    let _ = writeln!(
        svg,
        r##"    <!-- Snapshot heading -->
    <text x="61" y="131" class="eyebrow muted">AT A GLANCE</text>
    <text x="59" y="169" font-size="38" font-weight="900"
          font-style="italic" letter-spacing="-1.8"
          fill="url(#ncAlu)">{}</text>
    <text x="134" y="168" font-size="14"
          font-weight="700" fill="#F3F4F7">instances</text>
    <text x="61" y="190" font-size="11.5" class="muted">
      Idle vs. active load
    </text>"##,
        xml_escape(&count_text)
    );
    svg.push_str(r##"

    <!-- RAM -->
    <g>
      <text x="263" y="131" class="eyebrow muted">RAM PER INSTANCE</text>

      <text x="262" y="167" class="metric" fill="url(#ncAlu)">"##);
    let _ = write!(svg, "{}", xml_escape(&per_idle));
    svg.push_str(r##"<tspan dx="4" class="unit">MiB</tspan></text>

      <text x="370" y="167" class="metric" fill="url(#activeText)">"##);
    let _ = write!(svg, "{}", xml_escape(&per_active));
    svg.push_str(r##"<tspan dx="4" class="unit">MiB</tspan></text>

      <path d="M264 181H273L277 188H268Z" fill="url(#ncAlu)"/>
      <text x="283" y="189" class="small silver">Idle</text>

      <path d="M372 181H381L385 188H376Z" fill="url(#ncBlade)"/>
      <text x="391" y="189" class="small red">Active</text>
    </g>

    <!-- CPU -->
    <g>
      <text x="504" y="131" class="eyebrow muted">MACHINE CPU LOAD</text>

      <text x="503" y="167" class="metric" fill="url(#ncAlu)">"##);
    let _ = write!(svg, "{}", xml_escape(&cpu_idle));
    svg.push_str(r##"<tspan dx="1" class="unit">%</tspan></text>

      <text x="610" y="167" class="metric" fill="url(#activeText)">"##);
    let _ = write!(svg, "{}", xml_escape(&cpu_active));
    svg.push_str(r##"<tspan dx="1" class="unit">%</tspan></text>

      <path d="M505 181H514L518 188H509Z" fill="url(#ncAlu)"/>
      <text x="524" y="189" class="small silver">Idle</text>

      <path d="M612 181H621L625 188H616Z" fill="url(#ncBlade)"/>
      <text x="631" y="189" class="small red">Active</text>
    </g>

    <!-- GPU -->
    <g>
      <text x="749" y="131" class="eyebrow muted">GPU MEMORY</text>
      <text x="748" y="167" class="metric" fill="url(#ncAlu)">"##);
    let _ = write!(svg, "{}", xml_escape(&gpu_value));
    if gpu_bytes.is_some() {
        svg.push_str(r##"<tspan dx="4" class="unit">MiB</tspan>"##);
    }
    svg.push_str(r##"</text>

      <path d="M750 184L754 188L761 180"
            stroke="#A6A7B7" stroke-width="1.6"
            stroke-linecap="round" stroke-linejoin="round" fill="none"/>
      <text x="768" y="189" class="small muted">"##);
    let _ = write!(svg, "{}", xml_escape(gpu_caption));
    svg.push_str(r##"</text>
    </g>
  </g>

"##);
    let memory_groups = panel_groups(report, PanelKind::Memory);
    let cpu_groups = panel_groups(report, PanelKind::Cpu);
    let empty = report.results.is_empty();
    render_new_chart_block(&mut svg, PanelKind::Memory, &memory_groups, empty);
    svg.push('\n');
    render_new_chart_block(&mut svg, PanelKind::Cpu, &cpu_groups, empty);
    svg.push('\n');
    svg.push_str(USAGE_SVG_SIGNATURE);
    svg.push_str("</svg>\n");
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
        assert!(svg.contains("xmlns:xlink=\"http://www.w3.org/1999/xlink\""));
        assert!(svg.contains("#1B1B23"));
        assert!(svg.contains("#FF241D"));
        assert!(svg.contains("LATEST RELEASE"));
        assert!(svg.contains(">v1.2.3<"));
        assert!(svg.contains("Memory"));
        assert!(svg.contains("Total RAM (RSS) across all instances"));
        assert!(svg.contains("CPU load"));
        assert!(svg.contains("Share of total machine capacity"));
        assert!(svg.contains(">10<"));
        assert!(svg.contains(">50<"));
        assert!(svg.contains(">100<"));
        assert!(svg.contains("Idle"));
        assert!(svg.contains("Active load"));
        assert!(svg.contains("Measured 2023-11-14 UTC"));
        assert!(svg.contains("AT A GLANCE"));
        assert!(svg.contains("RAM PER INSTANCE"));
        assert!(svg.contains("MACHINE CPU LOAD"));
        assert!(svg.contains("GPU MEMORY"));
        assert!(svg.contains("n/a on this runner"));
        assert!(svg.contains("@keyframes reveal"));
        assert!(svg.contains("@keyframes appear"));
        assert!(svg.contains("animation-delay:.55s"));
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
