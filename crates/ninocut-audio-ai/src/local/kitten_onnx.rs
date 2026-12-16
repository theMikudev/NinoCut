//! Compatibility graph rewrites for the curated Kitten TTS ONNX export.
//!
//! The pinned `kitten-tts-nano-0.8` export contains several constructs that
//! `tract-onnx` 0.22.6 does not execute or infer:
//!
//! - The text-to-frame alignment matrix is built with a dynamic `Loop` over
//!   ONNX sequence operations (a lowered `repeat_interleave`). tract does not
//!   execute `Loop` or sequence tensors, so that subgraph is replaced with an
//!   equivalent standard-operator prefix-sum/broadcast mask using `F32`
//!   duration arithmetic (small exact integers, avoiding a tract `TDim`
//!   `Range` output-fact mismatch).
//! - Shape `Where(Equal(shape, -1s), ones, shape)` repairs compare symbolic
//!   `TDim` tensors and are reconstructed from existing shape fragments.
//! - The pinned single-element `TopK` and constant `Range`/`If` nodes are
//!   replaced with their exact constants or equivalent `Squeeze`/`Identity`
//!   operators.
//! - The `l_sin_gen` linear `Resize` is lowered to the average of two gathered
//!   input samples because tract cannot shape-infer fractional scales.
//! - `sequence_lens` on the batch-1 `LSTM` nodes is cleared (it always equals
//!   the full token count), and unseeded `Random*Like` nodes receive fixed
//!   seeds so synthesis is deterministic.
//!
//! Every rewrite validates the exact pinned graph layout and input/output
//! names first; any unexpected model fails with a typed `unsupported` error
//! instead of producing a different computation.

use tract_onnx::pb;
use tract_onnx::pb::attribute_proto::AttributeType;
use tract_onnx::pb::tensor_proto::DataType;

use crate::AiError;

const SCATTER_OUTPUT: &str = "/ScatterND_output_0";
const DURATION_OUTPUT: &str = "duration";
const UNSUPPORTED_OPS: &[&str] = &[
    "Loop",
    "SequenceEmpty",
    "SequenceAt",
    "SequenceInsert",
    "SequenceErase",
    "SequenceConstruct",
    "SequenceLength",
    "SplitToSequence",
    "ConcatFromSequence",
];

const PREFIX: &str = "__ninocut_kitten_";

fn unsupported(reason: &str) -> AiError {
    AiError::Unsupported(format!(
        "unsupported Kitten ONNX graph for bundled runtime: {reason}"
    ))
}

fn int64_initializer(name: &str, dims: &[i64], values: &[i64]) -> pb::TensorProto {
    pb::TensorProto {
        dims: dims.to_vec(),
        data_type: DataType::Int64 as i32,
        name: name.to_string(),
        int64_data: values.to_vec(),
        ..Default::default()
    }
}

fn f32_initializer(name: &str, dims: &[i64], values: &[f32]) -> pb::TensorProto {
    pb::TensorProto {
        dims: dims.to_vec(),
        data_type: DataType::Float as i32,
        name: name.to_string(),
        float_data: values.to_vec(),
        ..Default::default()
    }
}

fn int_attribute(name: &str, value: i64) -> pb::AttributeProto {
    pb::AttributeProto {
        name: name.to_string(),
        r#type: AttributeType::Int as i32,
        i: value,
        ..Default::default()
    }
}

fn float_attribute(name: &str, value: f32) -> pb::AttributeProto {
    pb::AttributeProto {
        name: name.to_string(),
        r#type: AttributeType::Float as i32,
        f: value,
        ..Default::default()
    }
}

fn node(
    name: &str,
    op_type: &str,
    inputs: &[&str],
    outputs: &[&str],
    attributes: Vec<pb::AttributeProto>,
) -> pb::NodeProto {
    pb::NodeProto {
        input: inputs.iter().map(|value| (*value).to_string()).collect(),
        output: outputs.iter().map(|value| (*value).to_string()).collect(),
        name: name.to_string(),
        op_type: op_type.to_string(),
        attribute: attributes,
        ..Default::default()
    }
}

fn replacement_nodes() -> (Vec<pb::NodeProto>, Vec<pb::TensorProto>) {
    let axis0 = format!("{PREFIX}axis0");
    let axes0 = format!("{PREFIX}axes0");
    let axes1 = format!("{PREFIX}axes1");
    let zero = format!("{PREFIX}zero");
    let one = format!("{PREFIX}one");
    let duration_f32 = format!("{PREFIX}duration_f32");
    let starts = format!("{PREFIX}starts");
    let ends = format!("{PREFIX}ends");
    let total = format!("{PREFIX}total");
    let frames = format!("{PREFIX}frames");
    let starts_2d = format!("{PREFIX}starts_2d");
    let ends_2d = format!("{PREFIX}ends_2d");
    let frames_2d = format!("{PREFIX}frames_2d");
    let after_start = format!("{PREFIX}after_start");
    let before_end = format!("{PREFIX}before_end");
    let mask = format!("{PREFIX}mask");

    let initializers = vec![
        int64_initializer(&axis0, &[], &[0]),
        int64_initializer(&axes0, &[1], &[0]),
        int64_initializer(&axes1, &[1], &[1]),
        f32_initializer(&zero, &[], &[0.0]),
        f32_initializer(&one, &[], &[1.0]),
    ];

    let nodes = vec![
        node(
            &format!("{PREFIX}DurationF32"),
            "Cast",
            &[DURATION_OUTPUT],
            &[&duration_f32],
            vec![int_attribute(
                "to",
                i64::from(DataType::Float as i32),
            )],
        ),
        node(
            &format!("{PREFIX}CumSum"),
            "CumSum",
            &[&duration_f32, &axis0],
            &[&starts],
            vec![
                int_attribute("exclusive", 1),
                int_attribute("reverse", 0),
            ],
        ),
        node(
            &format!("{PREFIX}Ends"),
            "Add",
            &[&starts, &duration_f32],
            &[&ends],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}Total"),
            "ReduceSum",
            &[&duration_f32, &axes0],
            &[&total],
            vec![int_attribute("keepdims", 0)],
        ),
        node(
            &format!("{PREFIX}Range"),
            "Range",
            &[&zero, &total, &one],
            &[&frames],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}Starts2d"),
            "Unsqueeze",
            &[&starts, &axes1],
            &[&starts_2d],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}Ends2d"),
            "Unsqueeze",
            &[&ends, &axes1],
            &[&ends_2d],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}Frames2d"),
            "Unsqueeze",
            &[&frames, &axes0],
            &[&frames_2d],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}AfterStart"),
            "GreaterOrEqual",
            &[&frames_2d, &starts_2d],
            &[&after_start],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}BeforeEnd"),
            "Less",
            &[&frames_2d, &ends_2d],
            &[&before_end],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}And"),
            "And",
            &[&after_start, &before_end],
            &[&mask],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}Cast"),
            "Cast",
            &[&mask],
            &[SCATTER_OUTPUT],
            vec![int_attribute("to", i64::from(DataType::Float as i32))],
        ),
    ];
    (nodes, initializers)
}

/// Rewrite the pinned Kitten ONNX alignment subgraph in place.
pub(crate) fn patch_kitten_model(proto: &mut pb::ModelProto) -> Result<(), AiError> {
    let graph = proto
        .graph
        .as_mut()
        .ok_or_else(|| unsupported("model has no graph"))?;

    let duration_index = graph
        .node
        .iter()
        .position(|node| node.output.iter().any(|name| name == DURATION_OUTPUT))
        .ok_or_else(|| unsupported("graph has no duration output"))?;
    let scatter_index = graph
        .node
        .iter()
        .position(|node| node.output.iter().any(|name| name == SCATTER_OUTPUT))
        .ok_or_else(|| unsupported("graph has no alignment ScatterND node"))?;
    if scatter_index <= duration_index {
        return Err(unsupported(
            "alignment block does not follow the duration computation",
        ));
    }

    let block = &graph.node[duration_index + 1..=scatter_index];
    let has_loop = block.iter().any(|node| node.op_type == "Loop");
    let has_split = block
        .iter()
        .any(|node| node.op_type == "SplitToSequence");
    let has_concat = block
        .iter()
        .any(|node| node.op_type == "ConcatFromSequence");
    if !(has_loop && has_split && has_concat)
        || graph.node[scatter_index].op_type != "ScatterND"
    {
        return Err(unsupported(
            "unexpected alignment subgraph ops (model is not the pinned Kitten export)",
        ));
    }

    let mut removed_outputs = std::collections::BTreeSet::new();
    for (index, node) in graph.node.iter().enumerate() {
        let in_block = index > duration_index && index <= scatter_index;
        let is_sequence_op = UNSUPPORTED_OPS.contains(&node.op_type.as_str());
        if in_block || is_sequence_op {
            for output in &node.output {
                if !output.is_empty() && output != SCATTER_OUTPUT {
                    removed_outputs.insert(output.clone());
                }
            }
        }
    }
    for output in &removed_outputs {
        let still_used = graph.node.iter().enumerate().any(|(index, node)| {
            let removed = (index > duration_index && index <= scatter_index)
                || UNSUPPORTED_OPS.contains(&node.op_type.as_str());
            !removed && node.input.iter().any(|input| input == output)
        });
        if still_used {
            return Err(unsupported(&format!(
                "alignment block output '{output}' is used elsewhere"
            )));
        }
        if graph.output.iter().any(|value| &value.name == output)
            || graph.input.iter().any(|value| &value.name == output)
        {
            return Err(unsupported(&format!(
                "alignment block output '{output}' is a graph boundary"
            )));
        }
    }

    let (replacement, initializers) = replacement_nodes();
    let existing_initializer = graph
        .initializer
        .iter()
        .any(|init| init.name.starts_with(PREFIX));
    if existing_initializer {
        return Err(unsupported("model already contains rewrite initializers"));
    }

    let topk_index = graph
        .node
        .iter()
        .position(|node| node.name == "/text_encoder_1/TopK_1")
        .ok_or_else(|| unsupported("graph has no pinned TopK_1 node"))?;
    let topk = &graph.node[topk_index];
    if topk.op_type != "TopK"
        || topk.input
            != [
                "/Add_output_0".to_string(),
                "/text_encoder_1/Gather_5_output_0".to_string(),
            ]
        || topk.output
            != [
                "/text_encoder_1/TopK_1_output_0".to_string(),
                "/text_encoder_1/TopK_1_output_1".to_string(),
            ]
    {
        return Err(unsupported(
            "unexpected TopK_1 node layout (model is not the pinned Kitten export)",
        ));
    }
    let has_shape_producer = graph.node.iter().any(|node| {
        node.op_type == "Gather"
            && node.name == "/text_encoder_1/Gather_5"
            && node.input.first().map(String::as_str) == Some("/text_encoder_1/Shape_7_output_0")
            && node.input.get(1).map(String::as_str)
                == Some("/decoder/generator/reflection_pad/Constant_7_output_0")
    }) && graph.node.iter().any(|node| {
        node.op_type == "Shape"
            && node.output.iter().any(|name| name == "/text_encoder_1/Shape_7_output_0")
            && node.input.first().map(String::as_str) == Some("/Add_output_0")
    });
    if !has_shape_producer {
        return Err(unsupported(
            "unexpected TopK_1 length producer (model is not the pinned Kitten export)",
        ));
    }

    let mut new_nodes = Vec::with_capacity(graph.node.len());
    for (index, existing_node) in graph.node.drain(..).enumerate() {
        if index == duration_index + 1 {
            new_nodes.extend(replacement.iter().cloned());
        }
        let in_block = index > duration_index && index <= scatter_index;
        let is_sequence_op = UNSUPPORTED_OPS.contains(&existing_node.op_type.as_str());
        if in_block || is_sequence_op {
            continue;
        }
        if index == topk_index {
            new_nodes.push(node(
                "/text_encoder_1/TopK_1_values",
                "Identity",
                &["/Add_output_0"],
                &["/text_encoder_1/TopK_1_output_0"],
                Vec::new(),
            ));
            continue;
        }
        new_nodes.push(existing_node);
    }
    graph.node = new_nodes;
    graph.initializer.push(int64_initializer(
        "/text_encoder_1/TopK_1_output_1",
        &[1],
        &[0],
    ));

    let mut repaired_nodes = Vec::with_capacity(graph.node.len());
    let mut replaced_top_k_range = false;
    let mut extra_initializers: Vec<pb::TensorProto> = Vec::new();
    for existing_node in graph.node.drain(..) {
        match existing_node.name.as_str() {
            "/bert/Where" => {
                if existing_node.op_type != "Where"
                    || existing_node.input
                        != [
                            "/bert/Equal_output_0".to_string(),
                            "/bert/ConstantOfShape_output_0".to_string(),
                            "/bert/Reshape_output_0".to_string(),
                        ]
                    || existing_node.output != ["/bert/Where_output_0".to_string()]
                {
                    return Err(unsupported("unexpected /bert/Where layout"));
                }
                repaired_nodes.push(node(
                    "/bert/Where",
                    "Identity",
                    &["/bert/Reshape_output_0"],
                    &["/bert/Where_output_0"],
                    Vec::new(),
                ));
            }
            "/bert/Where_1" => {
                if existing_node.op_type != "Where"
                    || existing_node.input
                        != [
                            "/bert/Equal_1_output_0".to_string(),
                            "/bert/ConstantOfShape_1_output_0".to_string(),
                            "/bert/Reshape_1_output_0".to_string(),
                        ]
                    || existing_node.output != ["/bert/Where_1_output_0".to_string()]
                {
                    return Err(unsupported("unexpected /bert/Where_1 layout"));
                }
                repaired_nodes.push(node(
                    "/bert/Where_1",
                    "Identity",
                    &["/bert/Reshape_1_output_0"],
                    &["/bert/Where_1_output_0"],
                    Vec::new(),
                ));
            }
            "/Where" => {
                if existing_node.op_type != "Where"
                    || existing_node.input
                        != [
                            "/Equal_output_0".to_string(),
                            "/ConstantOfShape_1_output_0".to_string(),
                            "/Reshape_output_0".to_string(),
                        ]
                    || existing_node.output != ["/Where_output_0".to_string()]
                {
                    return Err(unsupported("unexpected /Where layout"));
                }
                repaired_nodes.push(node(
                    "/Where",
                    "Concat",
                    &["/Unsqueeze_2_output_0", "/Unsqueeze_2_output_0"],
                    &["/Where_output_0"],
                    vec![int_attribute("axis", 0)],
                ));
            }
            "/text_encoder_1/Where" => {
                if existing_node.op_type != "Where"
                    || existing_node.input
                        != [
                            "/text_encoder_1/Equal_output_0".to_string(),
                            "/text_encoder_1/ConstantOfShape_output_0".to_string(),
                            "/text_encoder_1/Reshape_output_0".to_string(),
                        ]
                    || existing_node.output != ["/text_encoder_1/Where_output_0".to_string()]
                {
                    return Err(unsupported("unexpected /text_encoder_1/Where layout"));
                }
                repaired_nodes.push(node(
                    "/text_encoder_1/Where",
                    "Concat",
                    &[
                        "/text_encoder_1/Unsqueeze_output_0",
                        "/text_encoder_1/Unsqueeze_1_output_0",
                        "/text_encoder_1/Unsqueeze_1_output_0",
                    ],
                    &["/text_encoder_1/Where_output_0"],
                    vec![int_attribute("axis", 0)],
                ));
            }
            "/decoder/generator/m_source/l_sin_gen/Where_1" => {
                if existing_node.op_type != "Where"
                    || existing_node.output
                        != ["/decoder/generator/m_source/l_sin_gen/Where_1_output_0".to_string()]
                {
                    return Err(unsupported("unexpected l_sin_gen/Where_1 layout"));
                }
                repaired_nodes.push(node(
                    "/decoder/generator/m_source/l_sin_gen/Where_1",
                    "Identity",
                    &["/decoder/generator/m_source/l_sin_gen/Shape_4_output_0"],
                    &["/decoder/generator/m_source/l_sin_gen/Where_1_output_0"],
                    Vec::new(),
                ));
            }
            "/decoder/generator/m_source/l_sin_gen/Where_4" => {
                if existing_node.op_type != "Where"
                    || existing_node.output
                        != ["/decoder/generator/m_source/l_sin_gen/Where_4_output_0".to_string()]
                {
                    return Err(unsupported("unexpected l_sin_gen/Where_4 layout"));
                }
                repaired_nodes.push(node(
                    "/decoder/generator/m_source/l_sin_gen/Where_4",
                    "Identity",
                    &["/decoder/generator/m_source/l_sin_gen/Shape_9_output_0"],
                    &["/decoder/generator/m_source/l_sin_gen/Where_4_output_0"],
                    Vec::new(),
                ));
            }
            "/text_encoder_1/Range" => {
                if existing_node.op_type != "Range"
                    || existing_node.input
                        != [
                            "onnx::Range_3985".to_string(),
                            "/text_encoder_1/ReduceProd_output_0".to_string(),
                            "onnx::Range_3986".to_string(),
                        ]
                    || existing_node.output != ["/text_encoder_1/Range_output_0".to_string()]
                {
                    return Err(unsupported("unexpected /text_encoder_1/Range layout"));
                }
                // Shape_6 is the shape of the constant [0] indices tensor, so
                // ReduceProd is always 1 and Range(0, 1, 1) is the constant [0].
                replaced_top_k_range = true;
            }
            "/Range" => {
                if existing_node.op_type != "Range"
                    || existing_node.input
                        != [
                            "onnx::Range_3985".to_string(),
                            "/ReduceMax_output_0".to_string(),
                            "onnx::Range_3986".to_string(),
                        ]
                    || existing_node.output != ["/Range_output_0".to_string()]
                {
                    return Err(unsupported("unexpected /Range layout"));
                }
                // Range(0, sequence_length, 1) for the sample dimension:
                // build the same 0..T-1 arange from input_ids so its tensor
                // shape carries the input sequence_length symbol instead of
                // introducing an unrelated Range symbol.
                extra_initializers.extend([
                    int64_initializer("/Range_fix_zero", &[], &[0]),
                    int64_initializer("/Range_fix_one", &[], &[1]),
                    int64_initializer("/Range_fix_squeeze_axes", &[1], &[0]),
                ]);
                repaired_nodes.push(node(
                    "/Range_fix_mul_zero",
                    "Mul",
                    &["input_ids", "/Range_fix_zero"],
                    &["/Range_fix_zeros"],
                    Vec::new(),
                ));
                repaired_nodes.push(node(
                    "/Range_fix_add_one",
                    "Add",
                    &["/Range_fix_zeros", "/Range_fix_one"],
                    &["/Range_fix_ones"],
                    Vec::new(),
                ));
                repaired_nodes.push(node(
                    "/Range_fix_squeeze",
                    "Squeeze",
                    &["/Range_fix_ones", "/Range_fix_squeeze_axes"],
                    &["/Range_fix_flat"],
                    Vec::new(),
                ));
                repaired_nodes.push(node(
                    "/Range_fix_cumsum",
                    "CumSum",
                    &["/Range_fix_flat", "/Range_fix_zero"],
                    &["/Range_fix_cumsum"],
                    Vec::new(),
                ));
                repaired_nodes.push(node(
                    "/Range_fix_sub_one",
                    "Sub",
                    &["/Range_fix_cumsum", "/Range_fix_one"],
                    &["/Range_output_0"],
                    Vec::new(),
                ));
            }
            "Range_3671" => {
                if existing_node.op_type != "Range"
                    || existing_node.input
                        != [
                            "onnx::Range_3985".to_string(),
                            "onnx::Cast_3983".to_string(),
                            "onnx::Range_3986".to_string(),
                        ]
                    || existing_node.output != ["onnx::Reshape_3987".to_string()]
                {
                    return Err(unsupported("unexpected Range_3671 layout"));
                }
                extra_initializers.push(int64_initializer(
                    "onnx::Reshape_3987",
                    &[1],
                    &[0],
                ));
            }
            "Range_3678" => {
                if existing_node.op_type != "Range"
                    || existing_node.input
                        != [
                            "onnx::Range_3985".to_string(),
                            "onnx::Cast_3990".to_string(),
                            "onnx::Range_3986".to_string(),
                        ]
                    || existing_node.output != ["onnx::Add_3994".to_string()]
                {
                    return Err(unsupported("unexpected Range_3678 layout"));
                }
                extra_initializers.push(int64_initializer(
                    "onnx::Add_3994",
                    &[9],
                    &[0, 1, 2, 3, 4, 5, 6, 7, 8],
                ));
            }
            "Range_3626" => {
                if existing_node.op_type != "Range"
                    || existing_node.input
                        != [
                            "onnx::Range_3985".to_string(),
                            "onnx::Cast_3938".to_string(),
                            "onnx::Range_3986".to_string(),
                        ]
                    || existing_node.output != ["onnx::Reshape_3942".to_string()]
                {
                    return Err(unsupported("unexpected Range_3626 layout"));
                }
                extra_initializers.push(int64_initializer(
                    "onnx::Reshape_3942",
                    &[1],
                    &[0],
                ));
            }
            "/decoder/generator/m_source/l_sin_gen/Resize" => {
                if existing_node.op_type != "Resize"
                    || existing_node.input
                        != [
                            "/decoder/generator/m_source/l_sin_gen/Transpose_output_0"
                                .to_string(),
                            String::new(),
                            "/decoder/generator/m_source/l_sin_gen/Constant_24_output_0"
                                .to_string(),
                        ]
                    || existing_node.output
                        != ["/decoder/generator/m_source/l_sin_gen/Resize_output_0".to_string()]
                {
                    return Err(unsupported("unexpected l_sin_gen Resize layout"));
                }
                let resize_prefix =
                    "/decoder/generator/m_source/l_sin_gen/Resize_fix";
                let shape_init = format!("{resize_prefix}_shape");
                let reshape_out = format!("{resize_prefix}_reshaped");
                let indices = format!("{resize_prefix}_indices");
                let gathered = format!("{resize_prefix}_gathered");
                let reduce_axes = format!("{resize_prefix}_reduce_axes");
                extra_initializers.extend([
                    int64_initializer(&shape_init, &[4], &[1, 9, -1, 300]),
                    int64_initializer(&indices, &[2], &[149, 150]),
                    int64_initializer(&reduce_axes, &[1], &[3]),
                ]);
                repaired_nodes.push(node(
                    &format!("{resize_prefix}_reshape"),
                    "Reshape",
                    &[
                        "/decoder/generator/m_source/l_sin_gen/Transpose_output_0",
                        &shape_init,
                    ],
                    &[&reshape_out],
                    Vec::new(),
                ));
                repaired_nodes.push(node(
                    &format!("{resize_prefix}_gather_node"),
                    "Gather",
                    &[&reshape_out, &indices],
                    &[&gathered],
                    vec![int_attribute("axis", 3)],
                ));
                repaired_nodes.push(node(
                    &format!("{resize_prefix}_reduce_mean_node"),
                    "ReduceMean",
                    &[&gathered, &reduce_axes],
                    &["/decoder/generator/m_source/l_sin_gen/Resize_output_0"],
                    vec![int_attribute("keepdims", 0)],
                ));
            }
            "/If" | "/If_1" => {
                let (input, output) = if existing_node.name == "/If" {
                    ("/F0_proj/Conv_output_0", "/If_output_0")
                } else {
                    ("/N_proj/Conv_output_0", "/If_1_output_0")
                };
                if existing_node.op_type != "If"
                    || existing_node.output != [output.to_string()]
                {
                    return Err(unsupported("unexpected If layout"));
                }
                if !extra_initializers
                    .iter()
                    .any(|init| init.name == "/If_fix_axes")
                {
                    extra_initializers.push(int64_initializer(
                        "/If_fix_axes",
                        &[1],
                        &[1],
                    ));
                }
                repaired_nodes.push(node(
                    &format!("{output}_fixed_squeeze"),
                    "Squeeze",
                    &[input, "/If_fix_axes"],
                    &[output],
                    Vec::new(),
                ));
            }
            "/text_encoder/lstm/LSTM"
            | "/text_encoder/lstms.0/LSTM"
            | "/text_encoder/lstms.2/LSTM" => {
                if existing_node.op_type != "LSTM"
                    || existing_node.input.get(4).map(String::as_str)
                        != Some("/text_encoder_1/Cast_5_output_0")
                {
                    return Err(unsupported("unexpected LSTM sequence_lens layout"));
                }
                // The sequence_lens input is the full (batch-1) token count,
                // so omitting it produces the same full-sequence LSTM result.
                let mut fixed = existing_node;
                fixed.input[4].clear();
                repaired_nodes.push(fixed);
            }
            _ => repaired_nodes.push(existing_node),
        }
    }
    graph.node = repaired_nodes;
    graph.initializer.extend(initializers);
    graph.initializer.extend(extra_initializers);
    if replaced_top_k_range {
        graph.initializer.push(int64_initializer(
            "/text_encoder_1/Range_output_0",
            &[1],
            &[0],
        ));
    }
    graph.value_info.retain(|info| {
        !removed_outputs.contains(&info.name)
            && info.name != SCATTER_OUTPUT
            && info.name != "/text_encoder_1/TopK_1_output_0"
            && info.name != "/text_encoder_1/TopK_1_output_1"
    });

    // The pinned export contains two unseeded Random*Like source-excitation
    // nodes. Give every random node a fixed seed so synthesis is deterministic.
    for node in &mut graph.node {
        if matches!(
            node.op_type.as_str(),
            "RandomUniform" | "RandomUniformLike" | "RandomNormal" | "RandomNormalLike"
        ) && !node.attribute.iter().any(|attribute| attribute.name == "seed")
        {
            node.attribute.push(float_attribute("seed", 1.0));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tract_onnx::tract_core::framework::Framework;

    fn value_info(
        name: &str,
        data_type: DataType,
        dims: &[i64],
    ) -> pb::ValueInfoProto {
        pb::ValueInfoProto {
            name: name.to_string(),
            r#type: Some(pb::TypeProto {
                denotation: String::new(),
                value: Some(pb::type_proto::Value::TensorType(pb::type_proto::Tensor {
                    elem_type: data_type as i32,
                    shape: Some(pb::TensorShapeProto {
                        dim: dims
                            .iter()
                            .map(|&dim| pb::tensor_shape_proto::Dimension {
                                denotation: String::new(),
                                value: Some(
                                    pb::tensor_shape_proto::dimension::Value::DimValue(dim),
                                ),
                            })
                            .collect(),
                    }),
                })),
            }),
            doc_string: String::new(),
        }
    }

    fn synthetic_model() -> pb::ModelProto {
        let nodes = vec![
            node("seq_empty", "SequenceEmpty", &[], &["/SequenceEmpty_output_0"], Vec::new()),
            node(
                "identity_duration",
                "Identity",
                &["durations"],
                &[DURATION_OUTPUT],
                Vec::new(),
            ),
            node("add", "Identity", &["durations"], &["/Add_output_0"], Vec::new()),
            node(
                "/text_encoder_1/Shape_7",
                "Shape",
                &["/Add_output_0"],
                &["/text_encoder_1/Shape_7_output_0"],
                Vec::new(),
            ),
            node(
                "/text_encoder_1/Gather_5",
                "Gather",
                &[
                    "/text_encoder_1/Shape_7_output_0",
                    "/decoder/generator/reflection_pad/Constant_7_output_0",
                ],
                &["/text_encoder_1/Gather_5_output_0"],
                Vec::new(),
            ),
            node(
                "/text_encoder_1/TopK_1",
                "TopK",
                &["/Add_output_0", "/text_encoder_1/Gather_5_output_0"],
                &[
                    "/text_encoder_1/TopK_1_output_0",
                    "/text_encoder_1/TopK_1_output_1",
                ],
                Vec::new(),
            ),
            node(
                "split",
                "SplitToSequence",
                &["durations"],
                &["/SplitToSequence_output_0"],
                Vec::new(),
            ),
            node(
                "loop",
                "Loop",
                &["/SequenceEmpty_output_0"],
                &["/Loop_output_0"],
                Vec::new(),
            ),
            node(
                "concat",
                "ConcatFromSequence",
                &["/SplitToSequence_output_0"],
                &["/ConcatFromSequence_output_0"],
                Vec::new(),
            ),
            node(
                "scatter",
                "ScatterND",
                &["/ConcatFromSequence_output_0"],
                &[SCATTER_OUTPUT],
                Vec::new(),
            ),
            node(
                "identity_waveform",
                "Identity",
                &[SCATTER_OUTPUT],
                &["waveform"],
                Vec::new(),
            ),
        ];
        pb::ModelProto {
            ir_version: 8,
            opset_import: vec![pb::OperatorSetIdProto {
                domain: String::new(),
                version: 13,
            }],
            graph: Some(pb::GraphProto {
                name: "kitten_synthetic".to_string(),
                node: nodes,
                initializer: vec![int64_initializer(
                    "/decoder/generator/reflection_pad/Constant_7_output_0",
                    &[1],
                    &[1],
                )],
                input: vec![value_info("durations", DataType::Int64, &[3])],
                output: vec![
                    value_info("waveform", DataType::Float, &[3, 5]),
                    value_info("duration", DataType::Int64, &[3]),
                ],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn patched_alignment_mask_matches_repeat_interleave() {
        let mut proto = synthetic_model();
        patch_kitten_model(&mut proto).unwrap();
        assert!(proto
            .graph
            .as_ref()
            .unwrap()
            .node
            .iter()
            .all(|node| !UNSUPPORTED_OPS.contains(&node.op_type.as_str())));
        let model = tract_onnx::onnx()
            .model_for_proto_model(&proto)
            .expect("parse patched model");
        let inputs = [crate::local::tts::OnnxInput::i64(
            "durations",
            vec![3],
            vec![2, 0, 3],
        )];
        let output =
            crate::local::tts::run_onnx_model(model, &inputs).expect("run patched model");
        let expected = vec![
            1.0f32, 1.0, 0.0, 0.0, 0.0, // token 0, duration 2
            0.0, 0.0, 0.0, 0.0, 0.0, // token 1, duration 0
            0.0, 0.0, 1.0, 1.0, 1.0, // token 2, duration 3
        ];
        assert_eq!(output, expected);

        let second = patch_kitten_model(&mut proto).unwrap_err();
        assert!(matches!(second, AiError::Unsupported(_)));
    }

    #[test]
    fn rejects_malformed_model() {
        let mut proto = pb::ModelProto::default();
        assert!(matches!(
            patch_kitten_model(&mut proto),
            Err(AiError::Unsupported(_))
        ));

        let mut proto = synthetic_model();
        let graph = proto.graph.as_mut().unwrap();
        graph.node.retain(|node| node.op_type != "Loop");
        assert!(matches!(
            patch_kitten_model(&mut proto),
            Err(AiError::Unsupported(_))
        ));
    }
}