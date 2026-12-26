//! M40 CSS text-align: justify v1 layout: soft-wrapped non-final line
//! justification, last-line/hard-break/preserved-newline exclusions,
//! text-indent, white-space modes, inline runs and nested fragments,
//! overflow-wrap/word-break, letter/word-spacing and text-transform
//! interactions, forced states, intrinsic-size invariance, and zero-field
//! serialization omission.

use ninocut_html::{
    compile, compile_with_measurer, compile_with_states, BoxId, Compilation, CompileOptions,
    ComputedStyle, ForcedStates, InteractionState, LayoutBox, NodeId, Size, TextAlign,
    TextLine, TextMeasurer, TextMetrics, TextRun,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn compile_html(html: &str, css: &str) -> Compilation {
    compile(html, &[css], &options()).expect("compile")
}

fn compile_html_states(html: &str, css: &str, states: &ForcedStates) -> Compilation {
    compile_with_states(html, &[css], &options(), states).expect("compile with states")
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn style<'a>(compilation: &'a Compilation, id: &str) -> &'a ComputedStyle {
    compilation
        .style(element(compilation, id))
        .unwrap_or_else(|| panic!("missing style html:{id}"))
}

fn box_id(compilation: &Compilation, id: &str) -> BoxId {
    let node = element(compilation, id);
    compilation
        .layout
        .iter()
        .find(|(_, layout_box)| layout_box.dom == node)
        .map(|(box_id, _)| box_id)
        .unwrap_or_else(|| panic!("missing layout box html:{id}"))
}

fn layout_box<'a>(compilation: &'a Compilation, id: &str) -> &'a LayoutBox {
    compilation
        .layout
        .get(box_id(compilation, id))
        .unwrap_or_else(|| panic!("missing layout box html:{id}"))
}

fn first_text_run_from(compilation: &Compilation, box_id: BoxId) -> Option<&TextRun> {
    let layout_box = compilation.layout.get(box_id)?;
    if let Some(run) = &layout_box.text {
        if !run.text.trim().is_empty() {
            return Some(run);
        }
    }
    for child in &layout_box.children {
        if let Some(run) = first_text_run_from(compilation, *child) {
            return Some(run);
        }
    }
    None
}

fn first_text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a TextRun {
    first_text_run_from(compilation, box_id(compilation, id))
        .unwrap_or_else(|| panic!("missing text run html:{id}"))
}

fn text_runs(compilation: &Compilation) -> Vec<&TextRun> {
    compilation
        .layout
        .iter()
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .collect()
}

fn collect_text_runs<'a>(
    compilation: &'a Compilation,
    box_id: BoxId,
    out: &mut Vec<&'a TextRun>,
) {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return;
    };
    if let Some(run) = &layout_box.text {
        if !run.text.trim().is_empty() {
            out.push(run);
        }
    }
    for child in &layout_box.children {
        collect_text_runs(compilation, *child, out);
    }
}

fn text_runs_in<'a>(compilation: &'a Compilation, box_id: BoxId) -> Vec<&'a TextRun> {
    let mut out = Vec::new();
    collect_text_runs(compilation, box_id, &mut out);
    out
}

fn trimmed_run<'a>(compilation: &'a Compilation, text: &str) -> &'a TextRun {
    text_runs(compilation)
        .into_iter()
        .find(|run| run.text.trim() == text)
        .unwrap_or_else(|| panic!("missing text run with trimmed text {text:?}"))
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn line_texts(run: &TextRun) -> Vec<&str> {
    run.lines.iter().map(|line| line.text.as_str()).collect()
}

#[test]
fn justify_expands_non_final_soft_wrapped_lines_and_keeps_last_or_unjustifiable_lines() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        .j {
            position: absolute; left: 20px; width: 50px;
            font-size: 10px; line-height: 16px; text-align: justify;
        }
        #wrap { top: 0; }
        #single { top: 64px; }
        #exact { top: 144px; width: 45px; }
        #overflow { top: 224px; width: 40px; }
        #zero { top: 288px; width: 0px; }
    </style><body>
        <div id="wrap" class="j">aaaa bbbb cc</div>
        <div id="single" class="j">aaaaaaaa bbbb cccc</div>
        <div id="exact" class="j">aaaa bbbb cc</div>
        <div id="overflow" class="j">aaaaaaaaaa bb cc</div>
        <div id="zero" class="j">aa bb</div>
    </body>"#;
    let compilation = compile_html(markup, "");
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    assert_eq!(style(&compilation, "wrap").text_align, TextAlign::Justify);

    let wrap_box = layout_box(&compilation, "wrap");
    let wrap = first_text_run(&compilation, "wrap");
    assert_eq!(line_texts(wrap), ["aaaa bbbb", "cc"]);
    assert_eq!(wrap.lines.len(), 2, "{:?}", wrap.lines);
    approx(wrap.lines[0].justify_extra_space, 5.0);
    approx(wrap.lines[0].rect.x - wrap_box.content.x, 0.0);
    approx(wrap.lines[0].rect.width, 50.0);
    approx(wrap.lines[1].justify_extra_space, 0.0);
    approx(wrap.lines[1].rect.x - wrap_box.content.x, 0.0);
    approx(wrap.lines[1].rect.width, 10.0);

    // Left alignment keeps the same wrapping and natural line geometry.
    let left_markup = markup.replace("text-align: justify", "text-align: left");
    let left = compile_html(&left_markup, "");
    assert!(left.diagnostics.is_empty(), "{:?}", left.diagnostics.as_slice());
    let left_wrap_box = layout_box(&left, "wrap");
    let left_wrap = first_text_run(&left, "wrap");
    assert_eq!(line_texts(left_wrap), line_texts(wrap));
    approx(left_wrap.lines[0].rect.x - left_wrap_box.content.x, 0.0);
    approx(left_wrap.lines[0].rect.width, 45.0);
    approx(left_wrap.lines[0].justify_extra_space, 0.0);
    approx(left_wrap.lines[1].rect.width, 10.0);
    approx(wrap_box.content.height, left_wrap_box.content.height);

    // A single-word line has no justifiable gaps even when leftover width exists.
    let single_box = layout_box(&compilation, "single");
    let single = first_text_run(&compilation, "single");
    assert_eq!(line_texts(single), ["aaaaaaaa", "bbbb cccc"]);
    approx(single.lines[0].justify_extra_space, 0.0);
    approx(single.lines[0].rect.x - single_box.content.x, 0.0);
    approx(single.lines[0].rect.width, 40.0);
    approx(single.lines[1].justify_extra_space, 0.0);
    approx(single.lines[1].rect.width, 45.0);

    // Zero leftover width on an exactly filled non-final line adds no spacing.
    let exact_box = layout_box(&compilation, "exact");
    let exact = first_text_run(&compilation, "exact");
    assert_eq!(line_texts(exact), ["aaaa bbbb", "cc"]);
    assert_eq!(exact.lines[0].rect.x - exact_box.content.x, 0.0);
    approx(exact.lines[0].rect.width, 45.0);
    approx(exact.lines[0].justify_extra_space, 0.0);
    approx(exact.lines[1].justify_extra_space, 0.0);

    // Overflowing single-word lines stay left and finite without justification.
    let overflow_box = layout_box(&compilation, "overflow");
    let overflow = first_text_run(&compilation, "overflow");
    assert_eq!(line_texts(overflow), ["aaaaaaaaaa", "bb cc"]);
    approx(overflow.lines[0].justify_extra_space, 0.0);
    approx(overflow.lines[0].rect.x - overflow_box.content.x, 0.0);
    approx(overflow.lines[0].rect.width, 50.0);
    assert!(overflow.lines[1].rect.width.is_finite());
    approx(overflow.lines[1].justify_extra_space, 0.0);

    // Degenerate zero-width containers place one overflowing word per line.
    let zero = first_text_run(&compilation, "zero");
    assert_eq!(line_texts(zero), ["aa", "bb"]);
    for line in &zero.lines {
        assert!(line.rect.width.is_finite() && line.rect.width >= 0.0);
        approx(line.justify_extra_space, 0.0);
    }
}

#[test]
fn justify_alignments_single_line_and_non_justify_outputs_are_unchanged() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        .single {
            position: absolute; left: 10px; width: 100px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #sl { top: 0; text-align: left; }
        #sc { top: 20px; text-align: center; }
        #sr { top: 40px; text-align: right; }
        #sj { top: 60px; text-align: justify; }
        .wrap {
            position: absolute; left: 10px; width: 30px;
            font-size: 10px; line-height: 16px;
        }
        #wl { top: 80px; text-align: left; }
        #wc { top: 120px; text-align: center; }
        #wr { top: 160px; text-align: right; }
        #wj { top: 200px; text-align: justify; }
    </style><body>
        <div id="sl" class="single">aa bb</div>
        <div id="sc" class="single">aa bb</div>
        <div id="sr" class="single">aa bb</div>
        <div id="sj" class="single">aa bb</div>
        <div id="wl" class="wrap">aa bb cc</div>
        <div id="wc" class="wrap">aa bb cc</div>
        <div id="wr" class="wrap">aa bb cc</div>
        <div id="wj" class="wrap">aa bb cc</div>
    </body>"#;
    let compilation = compile_html(markup, "");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let sl_box = layout_box(&compilation, "sl");
    let sl = first_text_run(&compilation, "sl");
    let sc_box = layout_box(&compilation, "sc");
    let sc = first_text_run(&compilation, "sc");
    let sr_box = layout_box(&compilation, "sr");
    let sr = first_text_run(&compilation, "sr");
    let sj_box = layout_box(&compilation, "sj");
    let sj = first_text_run(&compilation, "sj");
    approx(sl.lines[0].rect.x - sl_box.content.x, 0.0);
    approx(sc.lines[0].rect.x - sc_box.content.x, 37.5);
    approx(sr.lines[0].rect.x - sr_box.content.x, 75.0);
    approx(sl.lines[0].rect.width, 25.0);
    approx(sc.lines[0].rect.width, 25.0);
    approx(sr.lines[0].rect.width, 25.0);
    approx(sj.lines[0].justify_extra_space, 0.0);
    approx(sj.lines[0].rect.x - sj_box.content.x, 0.0);
    approx(sj.lines[0].rect.width, 25.0);
    assert_eq!(
        line_texts(sj),
        line_texts(sl),
        "single-line justify must keep left alignment geometry"
    );

    for (id, expected_width, expected_left_x, expected_last_x) in [
        ("wl", 25.0, 0.0, 0.0),
        ("wc", 25.0, 2.5, 10.0),
        ("wr", 25.0, 5.0, 20.0),
    ] {
        let container = layout_box(&compilation, id);
        let run = first_text_run(&compilation, id);
        assert_eq!(line_texts(run), ["aa bb", "cc"], "{id}");
        approx(run.lines[0].rect.x - container.content.x, expected_left_x);
        approx(run.lines[0].rect.width, expected_width);
        approx(run.lines[1].rect.x - container.content.x, expected_last_x);
        approx(run.lines[1].rect.width, 10.0);
        for line in &run.lines {
            approx(line.justify_extra_space, 0.0);
        }
    }

    let wj_box = layout_box(&compilation, "wj");
    let wj = first_text_run(&compilation, "wj");
    assert_eq!(line_texts(wj), ["aa bb", "cc"]);
    approx(wj.lines[0].justify_extra_space, 5.0);
    approx(wj.lines[0].rect.x - wj_box.content.x, 0.0);
    approx(wj.lines[0].rect.width, 30.0);
    approx(wj.lines[1].justify_extra_space, 0.0);
    approx(wj.lines[1].rect.x - wj_box.content.x, 0.0);
    approx(wj.lines[1].rect.width, 10.0);
}

#[test]
fn justify_uses_reduced_text_indent_first_line_width_and_full_later_width() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        #indent {
            position: absolute; left: 20px; top: 0; width: 64px;
            font-size: 10px; line-height: 16px; text-align: justify;
            text-indent: 10px;
        }
    </style><body><div id="indent">aaaa bbbb cc dd ee ff gg</div></body>"#;
    let compilation = compile_html(markup, "");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    let container = layout_box(&compilation, "indent");
    let run = first_text_run(&compilation, "indent");
    approx(run.style.text_indent, 10.0);
    assert_eq!(
        line_texts(run),
        ["aaaa bbbb", "cc dd ee ff", "gg"]
    );
    // First line: available 64 - 10 = 54, natural 45, extra 9.
    approx(run.lines[0].rect.x - container.content.x, 10.0);
    approx(run.lines[0].rect.width, 54.0);
    approx(run.lines[0].justify_extra_space, 9.0);
    // Second line: full 64 width, natural 55, three gaps, extra 3 each.
    approx(run.lines[1].rect.x - container.content.x, 0.0);
    approx(run.lines[1].rect.width, 64.0);
    approx(run.lines[1].justify_extra_space, 3.0);
    // Final line remains unexpanded.
    approx(run.lines[2].rect.x - container.content.x, 0.0);
    approx(run.lines[2].rect.width, 10.0);
    approx(run.lines[2].justify_extra_space, 0.0);
}

#[test]
fn justify_excludes_hard_breaks_preserved_newlines_and_preserved_whitespace() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        .j {
            position: absolute; left: 20px;
            font-size: 10px; line-height: 16px; text-align: justify;
        }
        #br { top: 0; width: 35px; }
        #pre-line { top: 80px; width: 50px; white-space: pre-line; }
        #pre { top: 160px; width: 50px; white-space: pre; }
        #pre-wrap { top: 240px; width: 50px; white-space: pre-wrap; }
        #break-spaces { top: 320px; width: 55px; white-space: break-spaces; }
        #tab { top: 400px; width: 200px; white-space: pre-wrap; }
    </style><body>
        <div id="br" class="j">aa bb<br>cc dd ee</div>
        <div id="pre-line" class="j">aa bb
cccc dddd ee</div>
        <div id="pre" class="j">aa  bb
cc dd ee</div>
        <div id="pre-wrap" class="j">aaaa  bbbb cc dd</div>
        <div id="break-spaces" class="j">aaaa bbbb cc dd</div>
        <div id="tab" class="j">aa	bb cc dd</div>
    </body>"#;
    let compilation = compile_html(markup, "");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let br_box = layout_box(&compilation, "br");
    let br_runs = text_runs_in(&compilation, box_id(&compilation, "br"));
    assert_eq!(br_runs.len(), 2, "{br_runs:?}");
    assert_eq!(line_texts(br_runs[0]), ["aa bb"]);
    assert_eq!(line_texts(br_runs[1]), ["cc dd", "ee"]);
    approx(br_runs[0].lines[0].rect.x - br_box.content.x, 0.0);
    approx(br_runs[0].lines[0].rect.width, 25.0);
    approx(br_runs[0].lines[0].justify_extra_space, 0.0);
    approx(br_runs[1].lines[0].rect.x - br_box.content.x, 0.0);
    approx(br_runs[1].lines[0].rect.width, 35.0);
    approx(br_runs[1].lines[0].justify_extra_space, 10.0);
    approx(br_runs[1].lines[1].rect.width, 10.0);
    approx(br_runs[1].lines[1].justify_extra_space, 0.0);

    let pre_line_box = layout_box(&compilation, "pre-line");
    let pre_line = first_text_run(&compilation, "pre-line");
    assert_eq!(line_texts(pre_line), ["aa bb", "cccc dddd", "ee"]);
    approx(pre_line.lines[0].rect.x - pre_line_box.content.x, 0.0);
    approx(pre_line.lines[0].rect.width, 25.0);
    approx(pre_line.lines[0].justify_extra_space, 0.0);
    approx(pre_line.lines[1].rect.width, 50.0);
    approx(pre_line.lines[1].justify_extra_space, 5.0);
    approx(pre_line.lines[2].justify_extra_space, 0.0);

    let pre_box = layout_box(&compilation, "pre");
    let pre = first_text_run(&compilation, "pre");
    assert_eq!(line_texts(pre), ["aa  bb", "cc dd ee"]);
    approx(pre.lines[0].rect.x - pre_box.content.x, 0.0);
    approx(pre.lines[0].rect.width, 30.0);
    approx(pre.lines[1].rect.width, 40.0);
    for line in &pre.lines {
        approx(line.justify_extra_space, 0.0);
    }

    let pre_wrap_box = layout_box(&compilation, "pre-wrap");
    let pre_wrap = first_text_run(&compilation, "pre-wrap");
    assert_eq!(line_texts(pre_wrap), ["aaaa  bbbb ", "cc dd"]);
    approx(pre_wrap.lines[0].rect.x - pre_wrap_box.content.x, 0.0);
    approx(pre_wrap.lines[0].rect.width, 55.0);
    approx(pre_wrap.lines[1].rect.width, 25.0);
    for line in &pre_wrap.lines {
        approx(line.justify_extra_space, 0.0);
    }

    let break_spaces_box = layout_box(&compilation, "break-spaces");
    let break_spaces = first_text_run(&compilation, "break-spaces");
    assert_eq!(line_texts(break_spaces), ["aaaa bbbb ", "cc dd"]);
    approx(break_spaces.lines[0].rect.x - break_spaces_box.content.x, 0.0);
    approx(break_spaces.lines[0].rect.width, 50.0);
    approx(break_spaces.lines[1].rect.width, 25.0);
    for line in &break_spaces.lines {
        approx(line.justify_extra_space, 0.0);
    }

    let tab_box = layout_box(&compilation, "tab");
    let tab = first_text_run(&compilation, "tab");
    assert_eq!(tab.lines.len(), 1, "{:?}", tab.lines);
    approx(tab.lines[0].rect.x - tab_box.content.x, 0.0);
    assert!(
        !tab.lines[0].tab_generated_space_offsets.is_empty(),
        "pre-wrap tab must record generated space offsets: {:?}",
        tab.lines[0]
    );
    assert!(tab.lines[0].text.starts_with("aa"), "{:?}", tab.lines[0]);
    assert!(tab.lines[0].text.contains("bb cc dd"), "{:?}", tab.lines[0]);
    approx(tab.lines[0].justify_extra_space, 0.0);
}

#[test]
fn justify_handles_inline_runs_nested_fragments_and_word_breaking() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        #inline {
            position: absolute; left: 20px; top: 0; width: 58px;
            font-size: 10px; line-height: 16px; text-align: justify;
        }
        #break {
            position: absolute; left: 20px; top: 80px; width: 54px;
            font-size: 10px; line-height: 16px; text-align: justify;
            word-break: break-all;
        }
        #anywhere {
            position: absolute; left: 20px; top: 160px; width: 54px;
            font-size: 10px; line-height: 16px; text-align: justify;
            overflow-wrap: anywhere;
        }
    </style><body>
        <div id="inline">aa <span id="outer"><span id="inner">bb cc </span>dd ee</span></div>
        <div id="break">aa bbbbbbbbb</div>
        <div id="anywhere">aa bbbbbbbbbbbbbbbbbbbb</div>
    </body>"#;
    let compilation = compile_html(markup, "");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let inline_box = layout_box(&compilation, "inline");
    let aa = trimmed_run(&compilation, "aa");
    let inner = trimmed_run(&compilation, "bb cc");
    let dd_ee = trimmed_run(&compilation, "dd ee");
    assert_eq!(line_texts(aa), ["aa"]);
    approx(aa.lines[0].justify_extra_space, 0.0);
    approx(aa.lines[0].rect.x - inline_box.content.x, 0.0);
    approx(aa.lines[0].rect.width, 10.0);

    assert_eq!(line_texts(inner), ["bb cc"]);
    approx(inner.lines[0].justify_extra_space, 1.0);
    approx(inner.lines[0].rect.x - inline_box.content.x, 16.0);
    approx(inner.lines[0].rect.width, 26.0);

    assert_eq!(line_texts(dd_ee), ["dd", "ee"]);
    approx(dd_ee.lines[0].justify_extra_space, 0.0);
    approx(dd_ee.lines[0].rect.x - inline_box.content.x, 48.0);
    approx(dd_ee.lines[0].rect.width, 10.0);
    approx(dd_ee.lines[1].rect.x - inline_box.content.x, 0.0);
    approx(dd_ee.lines[1].rect.width, 10.0);

    let inner_box = layout_box(&compilation, "inner");
    approx(inner_box.content.x - inline_box.content.x, 16.0);
    approx(inner_box.content.width, 26.0);
    let outer_box = layout_box(&compilation, "outer");
    // The outer span wraps onto the final line, so its content union starts
    // at the container start and spans from there through "dd" at line 1 end.
    approx(outer_box.content.x - inline_box.content.x, 0.0);
    approx(outer_box.content.width, 58.0);

    let break_box = layout_box(&compilation, "break");
    let break_run = first_text_run(&compilation, "break");
    assert_eq!(line_texts(break_run), ["aa bbbbbbb", "bb"]);
    approx(break_run.lines[0].rect.x - break_box.content.x, 0.0);
    approx(break_run.lines[0].rect.width, 54.0);
    approx(break_run.lines[0].justify_extra_space, 4.0);
    approx(break_run.lines[1].rect.x - break_box.content.x, 0.0);
    approx(break_run.lines[1].rect.width, 10.0);
    approx(break_run.lines[1].justify_extra_space, 0.0);

    let anywhere_box = layout_box(&compilation, "anywhere");
    let anywhere = first_text_run(&compilation, "anywhere");
    assert_eq!(
        line_texts(anywhere),
        ["aa", "bbbbbbbbbb", "bbbbbbbbbb"]
    );
    approx(anywhere.lines[0].rect.x - anywhere_box.content.x, 0.0);
    approx(anywhere.lines[0].rect.width, 10.0);
    for line in &anywhere.lines {
        approx(line.justify_extra_space, 0.0);
    }
}

#[test]
fn justify_combines_with_letter_word_spacing_and_text_transform() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        #letter {
            position: absolute; left: 20px; top: 0; width: 75px;
            font-size: 10px; line-height: 16px; text-align: justify;
            letter-spacing: 2px;
        }
        #word {
            position: absolute; left: 20px; top: 80px; width: 55px;
            font-size: 10px; line-height: 16px; text-align: justify;
            word-spacing: 4px;
        }
    </style><body>
        <div id="letter">aaaa bbbb cc</div>
        <div id="word">aaaa bbbb cc</div>
    </body>"#;
    let compilation = compile_html(markup, "");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let letter_box = layout_box(&compilation, "letter");
    let letter = first_text_run(&compilation, "letter");
    assert_eq!(line_texts(letter), ["aaaa bbbb", "cc"]);
    approx(letter.lines[0].justify_extra_space, 12.0);
    approx(letter.lines[0].rect.x - letter_box.content.x, 0.0);
    approx(letter.lines[0].rect.width, 75.0);
    approx(letter.lines[1].rect.width, 14.0);
    approx(letter.lines[1].justify_extra_space, 0.0);

    let word_box = layout_box(&compilation, "word");
    let word = first_text_run(&compilation, "word");
    assert_eq!(line_texts(word), ["aaaa bbbb", "cc"]);
    // Natural width is 20 + (20 + 5 + 4) = 49; one gap adds 6px leftover.
    approx(word.lines[0].justify_extra_space, 6.0);
    approx(word.lines[0].rect.x - word_box.content.x, 0.0);
    approx(word.lines[0].rect.width, 55.0);
    approx(word.lines[1].rect.width, 10.0);
    approx(word.lines[1].justify_extra_space, 0.0);

    struct CaseWidthMeasurer;

    impl TextMeasurer for CaseWidthMeasurer {
        fn measure(&self, text: &str, style: &ninocut_html::style::TextStyle) -> TextMetrics {
            let width: f32 = text
                .chars()
                .map(|character| {
                    if character == ' ' {
                        4.0
                    } else if character.is_uppercase() {
                        8.0
                    } else {
                        2.0
                    }
                })
                .sum();
            TextMetrics {
                width,
                height: style.font_size * 1.2,
                ascent: style.font_size * 0.8,
                descent: style.font_size * 0.2,
            }
        }
    }

    let upper_markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        #upper {
            position: absolute; left: 20px; top: 0; width: 44px;
            font-size: 10px; line-height: 12px; text-align: justify;
            text-transform: uppercase;
        }
    </style><body><div id="upper">aa bb cc</div></body>"#;
    let upper = compile_with_measurer(upper_markup, &[], &options(), &CaseWidthMeasurer)
        .expect("compile case-width");
    assert!(upper.diagnostics.is_empty(), "{:?}", upper.diagnostics.as_slice());
    let upper_box = layout_box(&upper, "upper");
    let upper_run = first_text_run(&upper, "upper");
    assert_eq!(line_texts(upper_run), ["AA BB", "CC"]);
    approx(upper_run.lines[0].justify_extra_space, 8.0);
    approx(upper_run.lines[0].rect.x - upper_box.content.x, 0.0);
    approx(upper_run.lines[0].rect.width, 44.0);
    approx(upper_run.lines[1].rect.width, 16.0);
    approx(upper_run.lines[1].justify_extra_space, 0.0);
}

#[test]
fn justify_forced_states_and_intrinsic_flex_grid_inline_block_sizes() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        #card {
            position: absolute; left: 10px; top: 0; width: 50px;
            font-size: 10px; line-height: 16px; text-align: left;
        }
        #card:hover { text-align: justify; }
        #card:focus { text-align: right; }
    </style><body><div id="card"><span id="label">aaaa bbbb cc</span></div></body>"#;
    let default = compile_html(markup, "");
    assert!(default.diagnostics.is_empty(), "{:?}", default.diagnostics.as_slice());
    assert_eq!(style(&default, "card").text_align, TextAlign::Left);
    let default_box = layout_box(&default, "card");
    let default_run = first_text_run(&default, "label");
    assert_eq!(line_texts(default_run), ["aaaa bbbb", "cc"]);
    approx(default_run.lines[0].rect.width, 45.0);
    approx(default_run.lines[0].justify_extra_space, 0.0);
    approx(default_run.lines[0].rect.x - default_box.content.x, 0.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered = compile_html_states(markup, "", &hover);
    assert_eq!(style(&hovered, "card").text_align, TextAlign::Justify);
    assert_eq!(style(&hovered, "label").text_align, TextAlign::Justify);
    let hover_box = layout_box(&hovered, "card");
    let hover_run = first_text_run(&hovered, "label");
    assert_eq!(line_texts(hover_run), ["aaaa bbbb", "cc"]);
    approx(hover_run.lines[0].rect.width, 50.0);
    approx(hover_run.lines[0].justify_extra_space, 5.0);
    approx(hover_run.lines[0].rect.x - hover_box.content.x, 0.0);
    approx(hover_run.lines[1].justify_extra_space, 0.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused = compile_html_states(markup, "", &focus);
    assert_eq!(style(&focused, "card").text_align, TextAlign::Right);
    let focus_box = layout_box(&focused, "card");
    let focus_run = first_text_run(&focused, "label");
    assert_eq!(line_texts(focus_run), ["aaaa bbbb", "cc"]);
    approx(focus_run.lines[0].rect.x - focus_box.content.x, 5.0);
    approx(focus_run.lines[0].rect.width, 45.0);
    approx(focus_run.lines[0].justify_extra_space, 0.0);
    approx(focus_run.lines[1].rect.x - focus_box.content.x, 40.0);

    let intrinsic_css = |align: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; padding: 0; }}
                #flex {{ display: flex; width: 50px; }}
                #flex-item {{ font-size: 10px; line-height: 16px; text-align: {align}; }}
                #inline-wrap {{ width: 50px; margin-top: 10px; }}
                #ib {{ display: inline-block; width: 50px; font-size: 10px; line-height: 16px; text-align: {align}; }}
                #ib-auto-wrap {{ width: 50px; margin-top: 10px; }}
                #ib-auto {{ display: inline-block; font-size: 10px; line-height: 16px; text-align: {align}; }}
                #grid {{ display: grid; grid-template-columns: 50px; width: 50px; margin-top: 10px; }}
                #grid-item {{ font-size: 10px; line-height: 16px; text-align: {align}; }}
                #grid-auto {{ display: grid; grid-template-columns: auto; width: 50px; margin-top: 10px; }}
                #grid-auto-item {{ font-size: 10px; line-height: 16px; text-align: {align}; }}
            </style><body>
                <div id="flex"><div id="flex-item">aaaa bbbb cccc</div></div>
                <div id="inline-wrap"><span id="ib">aaaa bbbb cccc</span></div>
                <div id="ib-auto-wrap"><span id="ib-auto">aaaa bbbb cccc</span></div>
                <div id="grid"><div id="grid-item">aaaa bbbb cccc</div></div>
                <div id="grid-auto"><div id="grid-auto-item">aaaa bbbb cccc</div></div>
            </body>"#
        )
    };
    let left = compile_html(&intrinsic_css("left"), "");
    let justify = compile_html(&intrinsic_css("justify"), "");
    assert!(left.diagnostics.is_empty(), "{:?}", left.diagnostics.as_slice());
    assert!(justify.diagnostics.is_empty(), "{:?}", justify.diagnostics.as_slice());
    for id in ["flex-item", "ib", "grid-item"] {
        let left_box = layout_box(&left, id);
        let justify_box = layout_box(&justify, id);
        approx(left_box.content.width, 50.0);
        approx(justify_box.content.width, 50.0);
        approx(left_box.content.height, 32.0);
        approx(justify_box.content.height, 32.0);
        let left_run = first_text_run(&left, id);
        let justify_run = first_text_run(&justify, id);
        assert_eq!(line_texts(justify_run), line_texts(left_run), "{id}");
        assert_eq!(line_texts(justify_run), ["aaaa bbbb", "cccc"], "{id}");
        for line in &left_run.lines {
            approx(line.justify_extra_space, 0.0);
        }
        approx(justify_run.lines[0].justify_extra_space, 5.0);
        approx(justify_run.lines[1].justify_extra_space, 0.0);
    }

    // Auto-width inline-block and auto grid track intrinsic sizes stay
    // identical under justify; the grid auto track keeps its max-content width.
    let left_ib_auto = layout_box(&left, "ib-auto");
    let justify_ib_auto = layout_box(&justify, "ib-auto");
    approx(left_ib_auto.content.width, 20.0);
    approx(justify_ib_auto.content.width, 20.0);
    approx(left_ib_auto.content.height, 48.0);
    approx(justify_ib_auto.content.height, 48.0);
    let left_ib_auto_run = first_text_run(&left, "ib-auto");
    let justify_ib_auto_run = first_text_run(&justify, "ib-auto");
    assert_eq!(
        line_texts(justify_ib_auto_run),
        line_texts(left_ib_auto_run)
    );
    assert_eq!(line_texts(justify_ib_auto_run), ["aaaa", "bbbb", "cccc"]);
    for line in &justify_ib_auto_run.lines {
        approx(line.justify_extra_space, 0.0);
    }

    let left_grid_auto = layout_box(&left, "grid-auto-item");
    let justify_grid_auto = layout_box(&justify, "grid-auto-item");
    approx(left_grid_auto.content.width, 70.0);
    approx(justify_grid_auto.content.width, 70.0);
    approx(
        justify_grid_auto.content.height,
        left_grid_auto.content.height,
    );
    let left_grid_auto_run = first_text_run(&left, "grid-auto-item");
    let justify_grid_auto_run = first_text_run(&justify, "grid-auto-item");
    assert_eq!(
        line_texts(justify_grid_auto_run),
        line_texts(left_grid_auto_run)
    );
    assert_eq!(line_texts(justify_grid_auto_run), ["aaaa bbbb cccc"]);
    approx(justify_grid_auto_run.lines[0].justify_extra_space, 0.0);
}

#[test]
fn justify_line_field_is_omitted_at_zero_and_deserializes_legacy_lines() {
    let markup = r#"<style>
        html, body { margin: 0; padding: 0; }
        #wrap {
            position: absolute; left: 20px; top: 0; width: 50px;
            font-size: 10px; line-height: 16px; text-align: justify;
        }
        #left {
            position: absolute; left: 20px; top: 80px; width: 50px;
            font-size: 10px; line-height: 16px; text-align: left;
        }
    </style><body>
        <div id="wrap">aaaa bbbb cc</div>
        <div id="left">aaaa bbbb cc</div>
    </body>"#;
    let compilation = compile_html(markup, "");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    let wrap = first_text_run(&compilation, "wrap");
    let left = first_text_run(&compilation, "left");
    let justified_value = serde_json::to_value(&wrap.lines[0]).expect("serialize justified line");
    let justified_extra = justified_value
        .get("justify_extra_space")
        .and_then(serde_json::Value::as_f64)
        .expect("justified line must serialize justify_extra_space");
    approx(justified_extra as f32, 5.0);

    let last_value = serde_json::to_value(&wrap.lines[1]).expect("serialize last line");
    assert!(
        last_value.get("justify_extra_space").is_none(),
        "zero justify_extra_space must be omitted: {last_value}"
    );
    let left_value = serde_json::to_value(&left.lines[0]).expect("serialize left line");
    assert!(
        left_value.get("justify_extra_space").is_none(),
        "unjustified line must omit justify_extra_space: {left_value}"
    );

    let mut legacy = justified_value.clone();
    legacy
        .as_object_mut()
        .expect("line object")
        .remove("justify_extra_space");
    let deserialized: TextLine =
        serde_json::from_value(legacy).expect("legacy line without justify_extra_space");
    assert_eq!(deserialized.text, wrap.lines[0].text);
    assert_eq!(deserialized.justify_extra_space.to_bits(), 0);
    let roundtrip: TextLine =
        serde_json::from_value(justified_value).expect("roundtrip justified line");
    assert_eq!(roundtrip, wrap.lines[0]);
}
