use ninocut_conformance::usage_benchmark::{
    aggregate_measurement, format_mib, format_percent, format_utc_date, render_usage_svg,
    xml_escape, CountResult, MeasurementSample, RunnerInfo, UsageBenchmarkReport,
    UsageMeasurement, USAGE_BENCHMARK_SCHEMA, USAGE_BENCHMARK_SVG_HEIGHT,
    USAGE_BENCHMARK_SVG_WIDTH,
};

fn measurement(instances: u32, rss_total: u64, cpu_process_sum: f64) -> UsageMeasurement {
    UsageMeasurement {
        instances,
        alive: instances,
        rss_total_bytes: rss_total,
        rss_per_instance_bytes: rss_total / u64::from(instances.max(1)),
        rss_peak_total_bytes: rss_total,
        cpu_process_percent_sum: cpu_process_sum,
        cpu_percent_of_machine: (cpu_process_sum / 4.0).clamp(0.0, 100.0),
        cpu_system_percent: (cpu_process_sum / 4.0).clamp(0.0, 100.0),
        gpu_memory_bytes: None,
    }
}

fn sample_report() -> UsageBenchmarkReport {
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
fn json_round_trip_keeps_all_schema_fields() {
    let report = sample_report();
    let json = serde_json::to_value(&report).expect("report must serialize");
    assert_eq!(json["schema"], USAGE_BENCHMARK_SCHEMA);
    assert_eq!(json["version"], "v1.2.3");
    assert_eq!(json["source_commit"], "abcdef123456");
    assert_eq!(json["generated_unix"], 1_700_000_000u64);
    assert_eq!(json["runner"]["os"], "windows");
    assert_eq!(json["runner"]["arch"], "x86_64");
    assert_eq!(json["runner"]["cpu_threads"], 4);
    assert_eq!(json["runner"]["total_ram_bytes"], 8u64 * 1024 * 1024 * 1024);
    assert_eq!(json["counts"], serde_json::json!([10, 50, 100]));
    assert_eq!(json["results"][0]["instances"], 10);
    for field in [
        "instances",
        "alive",
        "rss_total_bytes",
        "rss_per_instance_bytes",
        "rss_peak_total_bytes",
        "cpu_process_percent_sum",
        "cpu_percent_of_machine",
        "cpu_system_percent",
        "gpu_memory_bytes",
    ] {
        assert!(
            json["results"][0]["idle"].get(field).is_some(),
            "missing measurement field {field}"
        );
        assert!(
            json["results"][0]["active"].get(field).is_some(),
            "missing active measurement field {field}"
        );
    }
    assert!(json["results"][0]["idle"]["gpu_memory_bytes"].is_null());
    let parsed: UsageBenchmarkReport =
        serde_json::from_value(json).expect("report must deserialize");
    assert_eq!(parsed, report);
}

#[test]
fn formatting_helpers_handle_bounds_and_dates() {
    assert_eq!(format_mib(0), "0.0");
    assert_eq!(format_mib(1024 * 1024), "1.0");
    assert_eq!(format_mib(3 * 1024 * 1024 / 2), "1.5");
    assert_eq!(format_mib(10 * 1024 * 1024 + 1024 * 1024 / 5), "10.2");
    assert_eq!(format_percent(42.123), "42.1%");
    assert_eq!(format_percent(-5.0), "0.0%");
    assert_eq!(format_percent(150.0), "100.0%");
    assert_eq!(format_percent(f64::NAN), "0.0%");
    assert_eq!(format_percent(f64::INFINITY), "0.0%");
    assert_eq!(format_utc_date(0), "1970-01-01");
    assert_eq!(format_utc_date(86_399), "1970-01-01");
    assert_eq!(format_utc_date(86_400), "1970-01-02");
    assert_eq!(format_utc_date(1_700_000_000), "2023-11-14");
    assert_eq!(format_utc_date(1_709_164_800), "2024-02-29");
    assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
}

#[test]
fn aggregation_averages_samples_and_tracks_peak() {
    let samples = [
        MeasurementSample {
            rss_total_bytes: 100 * 1024 * 1024,
            cpu_process_percent_sum: 120.0,
            cpu_system_percent: 40.0,
            alive: 3,
        },
        MeasurementSample {
            rss_total_bytes: 200 * 1024 * 1024,
            cpu_process_percent_sum: 80.0,
            cpu_system_percent: 60.0,
            alive: 3,
        },
    ];
    let aggregated = aggregate_measurement(3, 4, Some(1024), &samples);
    assert_eq!(aggregated.instances, 3);
    assert_eq!(aggregated.alive, 3);
    assert_eq!(aggregated.rss_total_bytes, 150 * 1024 * 1024);
    assert_eq!(aggregated.rss_peak_total_bytes, 200 * 1024 * 1024);
    assert_eq!(aggregated.rss_per_instance_bytes, 50 * 1024 * 1024);
    assert_eq!(aggregated.cpu_process_percent_sum, 100.0);
    assert_eq!(aggregated.cpu_percent_of_machine, 25.0);
    assert_eq!(aggregated.cpu_system_percent, 50.0);
    assert_eq!(aggregated.gpu_memory_bytes, Some(1024));

    let clamped = aggregate_measurement(
        2,
        2,
        None,
        &[MeasurementSample {
            rss_total_bytes: 0,
            cpu_process_percent_sum: 250.0,
            cpu_system_percent: 150.0,
            alive: 1,
        }],
    );
    assert_eq!(clamped.alive, 1);
    assert_eq!(clamped.cpu_percent_of_machine, 100.0);
    assert_eq!(clamped.cpu_system_percent, 100.0);

    let empty = aggregate_measurement(10, 4, None, &[]);
    assert_eq!(empty.alive, 0);
    assert_eq!(empty.rss_total_bytes, 0);
    assert_eq!(empty.cpu_percent_of_machine, 0.0);
    assert_eq!(empty.gpu_memory_bytes, None);
}

#[test]
fn svg_contains_expected_labels_values_and_dimensions() {
    let svg = render_usage_svg(&sample_report());
    assert!(svg.starts_with("<svg "));
    let dimensions = format!(
        "width=\"{USAGE_BENCHMARK_SVG_WIDTH}\" height=\"{USAGE_BENCHMARK_SVG_HEIGHT}\""
    );
    assert!(svg.contains(dimensions.as_str()));
    let view_box = format!(
        "viewBox=\"0 0 {USAGE_BENCHMARK_SVG_WIDTH} {USAGE_BENCHMARK_SVG_HEIGHT}\""
    );
    assert!(svg.contains(view_box.as_str()));
    assert!(svg.contains("xmlns:xlink=\"http://www.w3.org/1999/xlink\""));
    assert!(svg.contains("#1B1B23"));
    assert!(svg.contains("#FF241D"));
    assert!(svg.contains("@keyframes reveal"));
    assert!(svg.contains("@keyframes appear"));
    assert!(svg.contains("Usage benchmark"));
    assert!(svg.contains("LATEST RELEASE"));
    assert!(svg.contains(">v1.2.3<"));
    assert!(svg.contains("Measured 2023-11-14 UTC"));
    assert!(svg.contains("Memory and CPU usage across 10, 50 and 100 instances"));
    assert!(svg.contains("Memory"));
    assert!(svg.contains("Total RAM (RSS) across all instances"));
    assert!(svg.contains("CPU load"));
    assert!(svg.contains("Share of total machine capacity"));
    assert!(svg.contains(">10<"));
    assert!(svg.contains(">50<"));
    assert!(svg.contains(">100<"));
    assert!(svg.contains(">Idle<"));
    assert!(svg.contains(">Active load<"));
    assert!(svg.contains("AT A GLANCE"));
    assert!(svg.contains("instances"));
    assert!(svg.contains("RAM PER INSTANCE"));
    assert!(svg.contains(">10.0<tspan"));
    assert!(svg.contains(">40.0<tspan"));
    assert!(svg.contains(">25.0<tspan"));
    assert!(svg.contains(">100.0<tspan"));
    assert!(svg.contains(">4,000.0<"));
    assert!(svg.contains(">3,000<"));
    assert!(svg.contains("GPU MEMORY"));
    assert!(svg.contains("n/a on this runner"));
    assert!(svg.contains("animation-delay:.55s"));
    assert!(svg.ends_with("</svg>\n"));
}
}

#[test]
fn svg_escapes_dynamic_text_and_reports_gpu_memory() {
    let mut report = sample_report();
    report.version = "v1.0.0<&\">".to_string();
    let svg = render_usage_svg(&report);
    assert!(svg.contains("v1.0.0&lt;&amp;&quot;&gt;"));
    assert!(!svg.contains("v1.0.0<"));
    assert!(!svg.contains("<script"));
}

#[test]
fn svg_handles_missing_or_zero_results_and_gpu_values() {
    let mut report = sample_report();
    report.results.clear();
    let svg = render_usage_svg(&report);
    assert!(svg.starts_with("<svg "));
    assert!(svg.ends_with("</svg>\n"));
    assert!(svg.contains(">0.0<tspan"));
    assert!(svg.contains("No data"));
    assert!(svg.contains("n/a on this runner"));
    assert!(!svg.contains("NaN"));
    assert!(!svg.contains("inf"));
    assert!(!svg.contains("null"));

    report.counts.clear();
    let svg = render_usage_svg(&report);
    assert!(svg.contains("No data"));

    let mut report = sample_report();
    report.results[2].active.gpu_memory_bytes = Some(512 * 1024 * 1024);
    let svg = render_usage_svg(&report);
    assert!(svg.contains("GPU memory: 512.0 MiB"));
    assert!(svg.contains("512.0<tspan"));
    assert!(svg.contains("Reported"));
    assert!(!svg.contains("n/a on this runner"));

    let mut report = sample_report();
    report.results[0].active.cpu_percent_of_machine = f64::NAN;
    report.results[0].active.rss_total_bytes = 0;
    let svg = render_usage_svg(&report);
    assert!(!svg.contains("NaN"));
}

#[test]
fn manifest_and_summary_helpers_describe_the_report() {
    let report = sample_report();
    let manifest = report.manifest();
    assert_eq!(manifest.schema, USAGE_BENCHMARK_SCHEMA);
    assert_eq!(manifest.version, "v1.2.3");
    assert_eq!(manifest.source_commit.as_deref(), Some("abcdef123456"));
    assert_eq!(manifest.generated_unix, 1_700_000_000);
    assert_eq!(report.result_for(50).map(|result| result.instances), Some(50));
    assert_eq!(report.primary_result().map(|result| result.instances), Some(100));
    let lines = report.summary_lines();
    assert!(lines.iter().any(|line| line.contains("v1.2.3")));
    assert!(lines.iter().any(|line| line.contains("100 instances")));
    assert!(lines.iter().any(|line| line.contains("GPU n/a")));
}
