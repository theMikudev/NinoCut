//! Compatibility graph rewrite for the curated Kitten TTS ONNX export.
//!
//! The pinned `kitten-tts-nano-0.8` export builds its text-to-frame alignment
//! matrix with a dynamic `Loop` over ONNX sequence operations (a lowered
//! `repeat_interleave`). The bundled `tract-onnx` runtime does not execute
//! `Loop` or sequence tensors, so this module replaces only that alignment
//! subgraph with an equivalent standard-operator prefix-sum mask.
//!
//! The rewrite is validated against the exact pinned graph layout. Any
//! unexpected model shape fails with a typed `unsupported` error instead of
//! producing a different computation.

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
        int64_initializer(&zero, &[], &[0]),
        int64_initializer(&one, &[], &[1]),
    ];

    let nodes = vec![
        node(
            &format!("{PREFIX}CumSum"),
            "CumSum",
            &[DURATION_OUTPUT, &axis0],
            &[&starts],
            vec![
                int_attribute("exclusive", 1),
                int_attribute("reverse", 0),
            ],
        ),
        node(
            &format!("{PREFIX}Ends"),
            "Add",
            &[&starts, DURATION_OUTPUT],
            &[&ends],
            Vec::new(),
        ),
        node(
            &format!("{PREFIX}Total"),
            "ReduceSum",
            &[DURATION_OUTPUT, &axes0],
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

    let mut new_nodes = Vec::with_capacity(graph.node.len());
    for (index, node) in graph.node.drain(..).enumerate() {
        if index == duration_index + 1 {
            new_nodes.extend(replacement.iter().cloned());
        }
        let in_block = index > duration_index && index <= scatter_index;
        let is_sequence_op = UNSUPPORTED_OPS.contains(&node.op_type.as_str());
        if in_block || is_sequence_op {
            continue;
        }
        new_nodes.push(node);
    }
    graph.node = new_nodes;
    graph.initializer.extend(initializers);
    graph
        .value_info
        .retain(|info| !removed_outputs.contains(&info.name) && info.name != SCATTER_OUTPUT);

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
                initializer: Vec::new(),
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