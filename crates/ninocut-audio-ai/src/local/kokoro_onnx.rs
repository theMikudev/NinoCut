//! Compatibility graph rewrites for the curated Kokoro ONNX export.
//!
//! The pinned `Kokoro-82M-v1.0-ONNX` export uses a few construct patterns that
//! `tract-onnx` 0.22.6 either mis-evaluates or cannot infer:
//!
//! - Shape `Where(Equal(shape, -1s), ones, shape)` repairs compare a symbolic
//!   `TDim` tensor with a concrete constant; tract falls back to comparing the
//!   shape tensor with itself and turns every repair into "all ones". Rewrites
//!   reconstruct the intended shape tuples from the existing shape fragments.
//! - The `l_sin_gen` linear `Resize` uses a fractional scale that tract cannot
//!   shape-infer; it is lowered to the equivalent average of two gathered
//!   input samples.
//! - The generator feeds rank-2 audio into ONNX `STFT`; a trailing unit axis
//!   is inserted for tract's rank-3 input expectation.
//! - Duration/frame `Range` nodes over symbolic `TDim` values are evaluated
//!   in `F32` (small exact integers) because tract infers a `TDim` output fact
//!   but returns an `I64` tensor.
//! - The `istft` `Slice` of the fixed-length `window_sum` uses a dynamic end
//!   bound that ONNX Runtime clamps; tract rejects out-of-bounds slices, so the
//!   full `window_sum` tensor is used directly.
//!
//! Every rewrite validates the exact pinned graph layout and input/output
//! names first; any unexpected model returns a typed `unsupported` error
//! instead of running a different computation.

use tract_onnx::pb;
use tract_onnx::pb::attribute_proto::AttributeType;
use tract_onnx::pb::tensor_proto::DataType;

use crate::AiError;

fn unsupported(reason: &str) -> AiError {
    AiError::Unsupported(format!(
        "unsupported Kokoro ONNX graph for bundled runtime: {reason}"
    ))
}

fn int_attribute(name: &str, value: i64) -> pb::AttributeProto {
    pb::AttributeProto {
        name: name.to_string(),
        r#type: AttributeType::Int as i32,
        i: value,
        ..Default::default()
    }
}

fn make_node(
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

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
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

const BERT_WHERE: &str = "/encoder/bert/Where";
const BERT_WHERE_1: &str = "/encoder/bert/Where_1";
const TEXT_ENCODER_WHERE: &str = "/encoder/predictor/text_encoder/Where";
const ISTFT_WHERE: &str = "/decoder/decoder/generator/istft/stft/Where";

/// Rewrite the pinned Kokoro shape-repair subgraphs in place.
pub(crate) fn patch_kokoro_model(proto: &mut pb::ModelProto) -> Result<(), AiError> {
    let graph = proto
        .graph
        .as_mut()
        .ok_or_else(|| unsupported("model has no graph"))?;

    for (name, expected_inputs, expected_output) in [
        (
            BERT_WHERE,
            strings(&[
                "/encoder/bert/Equal_output_0",
                "/encoder/bert/ConstantOfShape_1_output_0",
                "/encoder/bert/Concat_output_0",
            ]),
            "/encoder/bert/Where_output_0",
        ),
        (
            BERT_WHERE_1,
            strings(&[
                "/encoder/bert/Equal_1_output_0",
                "/encoder/bert/ConstantOfShape_2_output_0",
                "/encoder/bert/Reshape_1_output_0",
            ]),
            "/encoder/bert/Where_1_output_0",
        ),
        (
            TEXT_ENCODER_WHERE,
            strings(&[
                "/encoder/predictor/text_encoder/Equal_output_0",
                "/encoder/predictor/text_encoder/ConstantOfShape_output_0",
                "/encoder/predictor/text_encoder/Reshape_output_0",
            ]),
            "/encoder/predictor/text_encoder/Where_output_0",
        ),
        (
            ISTFT_WHERE,
            strings(&[
                "/decoder/decoder/generator/istft/stft/Equal_output_0",
                "/encoder/bert/ConstantOfShape_1_output_0",
                "/decoder/decoder/generator/istft/stft/Shape_1_output_0",
            ]),
            "/decoder/decoder/generator/istft/stft/Where_output_0",
        ),
    ] {
        let Some(node) = graph.node.iter().find(|node| node.name == name) else {
            return Err(unsupported(&format!("graph has no pinned node {name}")));
        };
        if node.op_type != "Where"
            || node.input != expected_inputs
            || node.output != strings(&[expected_output])
        {
            return Err(unsupported(&format!(
                "unexpected layout for pinned node {name}"
            )));
        }
    }

    if !graph.node.iter().any(|node| {
        node.name == "/encoder/predictor/text_encoder/Concat"
            && node.op_type == "Concat"
            && node.input
                == strings(&[
                    "/encoder/predictor/text_encoder/Unsqueeze_output_0",
                    "/encoder/predictor/text_encoder/Unsqueeze_1_output_0",
                    "/encoder/predictor/text_encoder/Constant_4_output_0",
                ])
    }) {
        return Err(unsupported(
            "graph has no pinned text_encoder shape tuple builder",
        ));
    }

    let stft_index = graph
        .node
        .iter()
        .position(|node| node.name == "/decoder/decoder/generator/STFT")
        .ok_or_else(|| unsupported("graph has no pinned generator STFT node"))?;
    let resize_index = graph
        .node
        .iter()
        .position(|node| node.name == "/decoder/decoder/generator/m_source/l_sin_gen/Resize")
        .ok_or_else(|| unsupported("graph has no pinned generator Resize node"))?;
    let resize = &graph.node[resize_index];
    if resize.op_type != "Resize"
        || resize.input
            != strings(&[
                "/decoder/decoder/generator/m_source/l_sin_gen/Transpose_output_0",
                "",
                "/decoder/decoder/generator/m_source/l_sin_gen/Constant_4_output_0",
            ])
        || resize.output
            != strings(&["/decoder/decoder/generator/m_source/l_sin_gen/Resize_output_0"])
    {
        return Err(unsupported("unexpected layout for pinned generator Resize"));
    }

    let stft = &graph.node[stft_index];
    if stft.op_type != "STFT"
        || stft.input
            != strings(&[
                "/decoder/decoder/generator/Reshape_3_output_0",
                "/decoder/decoder/generator/Constant_15_output_0",
                "/decoder/decoder/generator/Constant_17_output_0",
                "/decoder/decoder/generator/Constant_16_output_0",
            ])
        || stft.output != strings(&["/decoder/decoder/generator/STFT_output_0"])
    {
        return Err(unsupported("unexpected layout for pinned generator STFT"));
    }

    let encoder_range = graph
        .node
        .iter()
        .find(|node| node.name == "/encoder/Range")
        .ok_or_else(|| unsupported("graph has no pinned /encoder/Range node"))?;
    if encoder_range.op_type != "Range"
        || encoder_range.input
            != strings(&[
                "/encoder/bert/Constant_10_output_0",
                "/encoder/Cast_1_output_0",
                "/encoder/bert/Constant_1_output_0",
            ])
        || encoder_range.output != strings(&["/encoder/Range_output_0"])
    {
        return Err(unsupported("unexpected layout for pinned /encoder/Range"));
    }
    let istft_slice = graph
        .node
        .iter()
        .find(|node| node.name == "/decoder/decoder/generator/istft/stft/Slice_1")
        .ok_or_else(|| unsupported("graph has no pinned istft Slice_1 node"))?;
    if istft_slice.op_type != "Slice"
        || istft_slice.input
            != strings(&[
                "decoder.decoder.generator.stft.istft.stft.window_sum",
                "/decoder/Constant_1_output_0",
                "/decoder/decoder/generator/istft/stft/Unsqueeze_output_0",
                "/decoder/Constant_1_output_0",
                "/encoder/Constant_2_output_0",
            ])
        || istft_slice.output
            != strings(&["/decoder/decoder/generator/istft/stft/Slice_1_output_0"])
    {
        return Err(unsupported(
            "unexpected layout for pinned istft Slice_1 node",
        ));
    }
    if !graph
        .initializer
        .iter()
        .any(|init| init.name == "decoder.decoder.generator.stft.istft.stft.window_sum")
    {
        return Err(unsupported("graph has no pinned istft window_sum initializer"));
    }
    let encoder_unsqueeze = graph
        .node
        .iter()
        .find(|node| node.name == "/encoder/Unsqueeze_2")
        .ok_or_else(|| unsupported("graph has no pinned /encoder/Unsqueeze_2 node"))?;
    if encoder_unsqueeze.op_type != "Unsqueeze"
        || encoder_unsqueeze
            .input
            .first()
            .map(String::as_str)
            != Some("/encoder/CumSum_output_0")
        || encoder_unsqueeze.output != strings(&["/encoder/Unsqueeze_2_output_0"])
    {
        return Err(unsupported(
            "unexpected layout for pinned /encoder/Unsqueeze_2",
        ));
    }

    let mut rewired_nodes = Vec::with_capacity(graph.node.len() + 2);
    for mut node in graph.node.drain(..) {
        match node.name.as_str() {
            BERT_WHERE => {
                node = make_node(
                    BERT_WHERE,
                    "Identity",
                    &["/encoder/bert/Concat_output_0"],
                    &["/encoder/bert/Where_output_0"],
                    Vec::new(),
                );
            }
            BERT_WHERE_1 => {
                node = make_node(
                    BERT_WHERE_1,
                    "Identity",
                    &["/encoder/bert/Reshape_1_output_0"],
                    &["/encoder/bert/Where_1_output_0"],
                    Vec::new(),
                );
            }
            TEXT_ENCODER_WHERE => {
                node = make_node(
                    TEXT_ENCODER_WHERE,
                    "Concat",
                    &[
                        "/encoder/predictor/text_encoder/Unsqueeze_output_0",
                        "/encoder/predictor/text_encoder/Unsqueeze_1_output_0",
                        "/encoder/predictor/text_encoder/Unsqueeze_output_0",
                    ],
                    &["/encoder/predictor/text_encoder/Where_output_0"],
                    vec![int_attribute("axis", 0)],
                );
            }
            ISTFT_WHERE => {
                node = make_node(
                    ISTFT_WHERE,
                    "Identity",
                    &["/decoder/decoder/generator/istft/stft/Shape_1_output_0"],
                    &["/decoder/decoder/generator/istft/stft/Where_output_0"],
                    Vec::new(),
                );
            }
            "/encoder/Unsqueeze_2" => {
                // The frame-index mask compares this duration prefix sum
                // with the float frame indices; cast once so both sides of
                // the comparison share the same F32 datum type.
                rewired_nodes.push(make_node(
                    "/encoder/Unsqueeze_2_f32_cast",
                    "Cast",
                    &["/encoder/CumSum_output_0"],
                    &["/encoder/CumSum_f32"],
                    vec![int_attribute(
                        "to",
                        i64::from(DataType::Float as i32),
                    )],
                ));
                node.input[0] = "/encoder/CumSum_f32".to_string();
            }
            "/decoder/decoder/generator/istft/stft/Slice_1" => {
                // The export slices the 20-element window_sum tensor with the
                // dynamic sample count (always >= 20 because the ConvTranspose
                // output has at least one output window). ONNX Runtime clamps
                // the end bound to the tensor length; tract 0.22.6 rejects
                // out-of-bounds Slice instead, so use the full window_sum.
                node = make_node(
                    "/decoder/decoder/generator/istft/stft/Slice_1",
                    "Identity",
                    &["decoder.decoder.generator.stft.istft.stft.window_sum"],
                    &["/decoder/decoder/generator/istft/stft/Slice_1_output_0"],
                    Vec::new(),
                );
            }
            "/encoder/Range" => {
                // tract 0.22.6 evaluates a Range whose start datum type is
                // TDim to an I64 tensor while its inferred fact stays TDim,
                // failing in debug assertion builds. Compute the integer
                // frame indices in F32 instead (durations are small exact
                // integers).
                rewired_nodes.push(make_node(
                    "/encoder/Range_end_f32_cast",
                    "Cast",
                    &["/encoder/Cast_1_output_0"],
                    &["/encoder/Range_end_f32"],
                    vec![int_attribute(
                        "to",
                        i64::from(DataType::Float as i32),
                    )],
                ));
                node = make_node(
                    "/encoder/Range",
                    "Range",
                    &[
                        "/encoder/Range_fix_start_f32",
                        "/encoder/Range_end_f32",
                        "/encoder/Range_fix_step_f32",
                    ],
                    &["/encoder/Range_output_0"],
                    Vec::new(),
                );
            }
            _ => {}
        }
        rewired_nodes.push(node);
    }
    graph.node = rewired_nodes;
    graph.initializer.extend([
        f32_initializer("/encoder/Range_fix_start_f32", &[], &[0.0]),
        f32_initializer("/encoder/Range_fix_step_f32", &[], &[1.0]),
    ]);

    // Range_6494 produces a row offset for STFT overlap indices. Its limit is
    // the first dimension of a [1, samples] tensor, so it is always the
    // single element [0]; keep it as a constant int64 tensor instead of a
    // dynamic Range with a symbolic TDim input.
    let range_index = graph
        .node
        .iter()
        .position(|node| node.name == "Range_6494")
        .ok_or_else(|| unsupported("graph has no pinned Range_6494 node"))?;
    let range = &graph.node[range_index];
    if range.op_type != "Range"
        || range.input
            != strings(&[
                "/encoder/bert/Constant_10_output_0",
                "onnx::Range_6474",
                "/encoder/bert/Constant_1_output_0",
            ])
        || range.output != strings(&["onnx::Reshape_6477"])
    {
        return Err(unsupported("unexpected layout for pinned Range_6494"));
    }
    graph.node.remove(range_index);
    graph
        .initializer
        .push(int64_initializer("onnx::Reshape_6477", &[1], &[0]));

    // The l_sin_gen linear Resize scales [1, 9, 600*r] by 1/300 using
    // half_pixel coordinates. Each output j is the 50/50 blend of input
    // samples 300*j+149 and 300*j+150. tract 0.22.6 can only infer Resize
    // output shapes for concrete inputs or integer scales, so express the
    // same operation by reshaping to [1, 9, 2*r, 300], gathering both sample
    // offsets on the last axis, and taking the mean over them.
    let resize_prefix = "/decoder/decoder/generator/m_source/l_sin_gen/Resize_fix";
    let shape_init = format!("{resize_prefix}_shape");
    let reshape_out = format!("{resize_prefix}_reshaped");
    let indices = format!("{resize_prefix}_indices");
    let gathered = format!("{resize_prefix}_gathered");
    let reduce_axes = format!("{resize_prefix}_reduce_axes");
    graph.initializer.extend([
        int64_initializer(&shape_init, &[4], &[1, 9, -1, 300]),
        int64_initializer(&indices, &[2], &[149, 150]),
        int64_initializer(&reduce_axes, &[1], &[3]),
    ]);
    let replacement = vec![
        make_node(
            &format!("{resize_prefix}_reshape"),
            "Reshape",
            &[
                "/decoder/decoder/generator/m_source/l_sin_gen/Transpose_output_0",
                &shape_init,
            ],
            &[&reshape_out],
            Vec::new(),
        ),
        make_node(
            &format!("{resize_prefix}_gather_node"),
            "Gather",
            &[&reshape_out, &indices],
            &[&gathered],
            vec![int_attribute("axis", 3)],
        ),
        make_node(
            &format!("{resize_prefix}_reduce_mean_node"),
            "ReduceMean",
            &[&gathered, &reduce_axes],
            &["/decoder/decoder/generator/m_source/l_sin_gen/Resize_output_0"],
            vec![int_attribute("keepdims", 0)],
        ),
    ];
    // Node insertions and the Range removal above shift positions, so look
    // the Resize node up again by name before splicing the replacement.
    let resize_index = graph
        .node
        .iter()
        .position(|node| node.name == "/decoder/decoder/generator/m_source/l_sin_gen/Resize")
        .ok_or_else(|| unsupported("graph has no pinned generator Resize node"))?;
    graph.node.remove(resize_index);
    for (offset, replacement_node) in replacement.into_iter().enumerate() {
        graph.node.insert(resize_index + offset, replacement_node);
    }

    // The export feeds ONNX Runtime's rank-2 STFT input [batch, signal] while
    // tract requires the spec shape [batch, signal, 1]. Insert the trailing
    // unit axis so tract can lower the STFT to its rank-4 complex output.
    let stft_index = graph
        .node
        .iter()
        .position(|node| node.name == "/decoder/decoder/generator/STFT")
        .ok_or_else(|| unsupported("graph has no pinned generator STFT node"))?;
    let mut stft = graph.node[stft_index].clone();
    stft.input[0] = "/decoder/decoder/generator/STFT_signal".to_string();
    graph.node[stft_index] = stft;
    graph.node.insert(
        stft_index,
        make_node(
            "/decoder/decoder/generator/STFT_signal_unsqueeze",
            "Unsqueeze",
            &[
                "/decoder/decoder/generator/Reshape_3_output_0",
                "/decoder/decoder/generator/STFT_signal_axes",
            ],
            &["/decoder/decoder/generator/STFT_signal"],
            Vec::new(),
        ),
    );
    graph.initializer.push(int64_initializer(
        "/decoder/decoder/generator/STFT_signal_axes",
        &[1],
        &[2],
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::patch_kokoro_model;
    use crate::AiError;
    use tract_onnx::pb;

    #[test]
    fn rejects_malformed_model() {
        let mut proto = pb::ModelProto::default();
        assert!(matches!(
            patch_kokoro_model(&mut proto),
            Err(AiError::Unsupported(_))
        ));
    }
}