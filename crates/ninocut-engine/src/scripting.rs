//! Deterministic JavaScript-to-scene mutation.

use ninocut_core::{Color, NodeId};
use ninocut_js::{
    HostNode, HostSnapshot, JsConfig, JsRuntime, MemoryHost, NodeId as JsNodeId,
    ConsoleEntry,
};
use ninocut_scene::{NodeKind, Scene};
use serde::Serialize;

use crate::{EngineError, EngineResult};

#[derive(Debug, Clone, Serialize)]
pub struct ScriptReport {
    pub changed_nodes: usize,
    pub console: Vec<ConsoleEntry>,
}

pub fn run_scene_script(
    scene: &mut Scene,
    script: &str,
    frame_index: u64,
) -> EngineResult<ScriptReport> {
    let mut nodes = Vec::new();
    for node in scene.nodes() {
        let mut host = HostNode::new(node.id.as_str(), node.kind.kind_name())
            .map_err(|error| EngineError::invalid(format!("JS host node: {error}")))?;
        if let NodeKind::Text { content, .. } = &node.kind {
            host = host.with_text(content.clone());
        }
        if let Some(parent) = &node.parent {
            let parent = JsNodeId::new(parent.as_str())
                .map_err(|error| EngineError::invalid(format!("JS host parent: {error}")))?;
            host = host.with_parent(parent);
        }
        nodes.push(host);
    }
    let host = MemoryHost::new(HostSnapshot::new(nodes))
        .map_err(|error| EngineError::invalid(format!("JS host snapshot: {error}")))?;
    let mut config = JsConfig::default();
    config.start_time_ms = frame_index.saturating_mul(config.frame_interval_ms);
    let mut runtime = JsRuntime::new(host, config)
        .map_err(|error| EngineError::invalid(format!("JS runtime: {error}")))?;
    runtime
        .eval_script(script)
        .map_err(|error| EngineError::invalid(format!("JS script: {error}")))?;
    let console = runtime.take_console();
    let host = runtime.into_host();

    let mut changed_nodes = 0usize;
    for memory in host.nodes() {
        let Ok(id) = NodeId::new(memory.id.as_str()) else {
            continue;
        };
        if scene.node(&id).is_none() {
            continue;
        }
        let mut changed = false;
        scene
            .update_node(&id, |node| {
                if let NodeKind::Text { content, style, .. } = &mut node.kind {
                    if content != &memory.text {
                        *content = memory.text.clone();
                        changed = true;
                    }
                    if let Some(color) = memory.styles.get("color").and_then(|value| parse_css_color(value)) {
                        style.color = color;
                        changed = true;
                    }
                }
                if let Some(opacity) = memory
                    .styles
                    .get("opacity")
                    .and_then(|value| value.trim().parse::<f32>().ok())
                {
                    let opacity = opacity.clamp(0.0, 1.0);
                    if (node.opacity - opacity).abs() > f32::EPSILON {
                        node.opacity = opacity;
                        changed = true;
                    }
                }
                if let Some(display) = memory.styles.get("display") {
                    let visible = !display.trim().eq_ignore_ascii_case("none");
                    if node.visible != visible {
                        node.visible = visible;
                        changed = true;
                    }
                }
                if let Some(visibility) = memory.styles.get("visibility") {
                    let visible = !visibility.trim().eq_ignore_ascii_case("hidden");
                    if node.visible != visible {
                        node.visible = visible;
                        changed = true;
                    }
                }
                Ok(())
            })
            .map_err(|error| EngineError::invalid(format!("apply JS mutation: {error}")))?;
        if changed {
            changed_nodes += 1;
        }
    }

    Ok(ScriptReport {
        changed_nodes,
        console,
    })
}

fn parse_css_color(value: &str) -> Option<Color> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        if hex.len() == 6 {
            let red = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let green = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let blue = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some(Color::from_srgba8(red, green, blue, 255));
        }
        if hex.len() == 3 {
            let red = u8::from_str_radix(&hex[0..1].repeat(2), 16).ok()?;
            let green = u8::from_str_radix(&hex[1..2].repeat(2), 16).ok()?;
            let blue = u8::from_str_radix(&hex[2..3].repeat(2), 16).ok()?;
            return Some(Color::from_srgba8(red, green, blue, 255));
        }
    }
    if let Some(body) = value.strip_prefix("rgb(").and_then(|value| value.strip_suffix(')')) {
        let mut channels = body.split(',').map(|part| part.trim().parse::<u8>());
        let red = channels.next()?.ok()?;
        let green = channels.next()?.ok()?;
        let blue = channels.next()?.ok()?;
        if channels.next().is_some() {
            return None;
        }
        return Some(Color::from_srgba8(red, green, blue, 255));
    }
    None
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, NodeKind, Scene};

    use super::run_scene_script;

    #[test]
    fn script_mutates_scene_text_opacity_and_visibility() {
        let mut scene = Scene::new(100.0, 100.0, Color::BLACK).unwrap();
        let title = NodeId::new("title").unwrap();
        let box_id = NodeId::new("box").unwrap();
        let mut text = Node::new(title.clone(), NodeKind::text("Hello"));
        text.transform.position = ninocut_core::Vec3::new(10.0, 10.0, 0.0);
        scene.add_node(text).unwrap();
        let mut rect = Node::rect(box_id.clone(), Vec2::new(40.0, 40.0));
        rect.material.fill = Some(Color::WHITE);
        scene.add_node(rect).unwrap();

        let report = run_scene_script(
            &mut scene,
            r#"
            document.getElementById('title').textContent = 'Updated';
            document.getElementById('title').style.color = '#ff0000';
            document.getElementById('box').style.opacity = '0.5';
            document.getElementById('box').style.visibility = 'hidden';
            "#,
            0,
        )
        .unwrap();
        assert_eq!(report.changed_nodes, 2);
        let title = scene.node(&title).unwrap();
        match &title.kind {
            NodeKind::Text { content, style, .. } => {
                assert_eq!(content, "Updated");
                assert!((style.color.r - 1.0).abs() < 0.001);
            }
            _ => panic!("expected text node"),
        }
        let rect = scene.node(&box_id).unwrap();
        assert!((rect.opacity - 0.5).abs() < 0.001);
        assert!(!rect.visible);
    }

    #[test]
    fn forbidden_globals_return_typed_errors() {
        let mut scene = Scene::new(10.0, 10.0, Color::BLACK).unwrap();
        let error = run_scene_script(&mut scene, "fetch('https://example.com')", 0).unwrap_err();
        assert!(error.to_string().contains("JS script"));
    }
}