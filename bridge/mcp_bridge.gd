extends SceneTree

const ERR_PARSE: int = -32700
const ERR_INVALID_REQUEST: int = -32600
const ERR_METHOD_NOT_FOUND: int = -32601
const ERR_INVALID_PARAMS: int = -32602
const ERR_INTERNAL: int = -32603

const ERR_NODE_NOT_FOUND: int = -32001
const ERR_PROPERTY_NOT_FOUND: int = -32002
const ERR_METHOD_MISSING: int = -32003
const ERR_INVALID_NODE_TYPE: int = -32004
const ERR_CAPTURE_FAILED: int = -32005
const ERR_CROP_OUTSIDE: int = -32006
const ERR_SAVE_FAILED: int = -32007

const ERR_AMBIGUOUS_SELECTOR: int = -32010
const ERR_NOT_VISIBLE: int = -32011
const ERR_DISABLED: int = -32012
const ERR_ZERO_SIZE: int = -32013
const ERR_OCCLUDED: int = -32014

const ERR_WAIT_TIMEOUT: int = -32020

const OVERLAP_MIN_PX: float = 4.0
const VIEWPORT_TOLERANCE_PX: float = 1.0

var _peer: StreamPeerTCP = null
var _connected: bool = false
var _rx_bytes: PackedByteArray = PackedByteArray()
var _queue: Array[Dictionary] = []
var _busy: bool = false

var _token: String = ""
var _current_scene_path: String = ""
var _bootstrap_warnings: Array[String] = []


func _initialize() -> void:
	call_deferred("_start")


func _start() -> void:
	if DisplayServer.get_name() == "headless":
		push_error("mcp_bridge.gd cannot run with headless display driver")
		quit(2)
		return

	var port_str: String = OS.get_environment("GODOT_RUNTIME_MCP_PORT").strip_edges()
	var port: int = int(port_str) if port_str.is_valid_int() else 0
	_token = OS.get_environment("GODOT_RUNTIME_MCP_TOKEN")
	var env_scene: String = OS.get_environment("GODOT_RUNTIME_MCP_SCENE").strip_edges()

	if port <= 0 or port > 65535:
		push_error("GODOT_RUNTIME_MCP_PORT is missing or invalid: '%s'" % port_str)
		quit(2)
		return

	if _token.is_empty():
		push_error("GODOT_RUNTIME_MCP_TOKEN is missing or empty")
		quit(2)
		return

	_bootstrap_autoloads()

	var scene_path: String = env_scene
	if scene_path.is_empty():
		scene_path = str(ProjectSettings.get_setting("application/run/main_scene", ""))

	if scene_path.is_empty():
		push_error("No scene specified in GODOT_RUNTIME_MCP_SCENE or application/run/main_scene")
		quit(2)
		return

	var load_err: String = _load_scene_sync(scene_path)
	if not load_err.is_empty():
		push_error(load_err)
		quit(2)
		return

	# Let _ready() and initial layout pass execute before reporting sizes.
	await process_frame

	_peer = StreamPeerTCP.new()
	var err: Error = _peer.connect_to_host("127.0.0.1", port)
	if err != OK:
		push_error("Failed to initiate TCP connection to 127.0.0.1:%d (error %d)" % [port, err])
		quit(2)
		return

	var start_ms: int = Time.get_ticks_msec()
	while Time.get_ticks_msec() - start_ms < 5000:
		_peer.poll()
		var status: StreamPeerTCP.Status = _peer.get_status()
		if status == StreamPeerTCP.STATUS_CONNECTED:
			break
		if status == StreamPeerTCP.STATUS_ERROR or status == StreamPeerTCP.STATUS_NONE:
			push_error("TCP connection to 127.0.0.1:%d failed (status %d)" % [port, status])
			quit(2)
			return
		OS.delay_msec(10)

	if _peer.get_status() != StreamPeerTCP.STATUS_CONNECTED:
		push_error("Timed out connecting to 127.0.0.1:%d" % port)
		quit(2)
		return

	_peer.set_no_delay(true)
	_connected = true

	var version_info: Dictionary = Engine.get_version_info()
	var gpu_name: String = RenderingServer.get_video_adapter_name()
	var hello_params: Dictionary = {
		"token": _token,
		"godot_version": str(version_info.get("string", "")),
		"display_driver": DisplayServer.get_name(),
		"rendering_driver": RenderingServer.get_current_rendering_driver_name(),
		"gpu_device": gpu_name if not gpu_name.is_empty() else null,
		"viewport_size": _get_viewport_size(),
		"window_size": _get_window_size(),
		"scene": _current_scene_path,
		"bootstrap_warnings": _bootstrap_warnings,
	}
	_send_json({
		"jsonrpc": "2.0",
		"method": "bridge/hello",
		"params": hello_params,
	})


func _process(_delta: float) -> bool:
	if not _connected or _peer == null:
		return false

	_peer.poll()
	var status: StreamPeerTCP.Status = _peer.get_status()
	if status == StreamPeerTCP.STATUS_ERROR or status == StreamPeerTCP.STATUS_NONE:
		quit(0)
		return true
	if status != StreamPeerTCP.STATUS_CONNECTED:
		return false

	var avail: int = _peer.get_available_bytes()
	while avail > 0:
		var res: Array = _peer.get_partial_data(avail)
		var read_err: int = int(res[0])
		if read_err != OK:
			quit(0)
			return true
		var chunk: PackedByteArray = res[1]
		if chunk.is_empty():
			break
		_rx_bytes.append_array(chunk)
		avail = _peer.get_available_bytes()

	_drain_rx_lines()

	if not _busy and not _queue.is_empty():
		var next_req: Dictionary = _queue.pop_front()
		_busy = true
		_dispatch(next_req)

	return false


func _drain_rx_lines() -> void:
	while true:
		var nl_idx: int = _rx_bytes.find(10)
		if nl_idx == -1:
			break
		var line_bytes: PackedByteArray = _rx_bytes.slice(0, nl_idx)
		_rx_bytes = _rx_bytes.slice(nl_idx + 1)
		var line: String = line_bytes.get_string_from_utf8().strip_edges(false, true)
		if line.ends_with("\r"):
			line = line.substr(0, line.length() - 1)
		if line.is_empty():
			continue

		var parser := JSON.new()
		var parse_err: Error = parser.parse(line)
		if parse_err != OK:
			_send_error(null, ERR_PARSE, "Invalid JSON: %s" % parser.get_error_message(), null)
			continue
		var data: Variant = parser.data
		if not (data is Dictionary):
			_send_error(null, ERR_INVALID_REQUEST, "JSON-RPC request must be an object", null)
			continue
		var req: Dictionary = data
		_queue.append(req)


func _dispatch(req: Dictionary) -> void:
	var req_id: Variant = req.get("id", null)
	if req_id is float and req_id == float(int(req_id)):
		req_id = int(req_id)
	var method: String = str(req.get("method", ""))
	var raw_params: Variant = req.get("params", {})
	var params: Dictionary = raw_params if raw_params is Dictionary else {}

	if method.is_empty():
		_send_error(req_id, ERR_INVALID_REQUEST, "Missing JSON-RPC method", null)
		_busy = false
		return

	var outcome: Dictionary = {}
	match method:
		"get_ui_tree":
			outcome = _handle_get_ui_tree(params)
		"get_scene_tree":
			outcome = _handle_get_scene_tree(params)
		"audit_layout":
			outcome = _handle_audit_layout(params)
		"screenshot":
			outcome = await _handle_screenshot(params)
		"inspect_3d":
			outcome = await _handle_inspect_3d(params)
		"click":
			outcome = await _handle_click(params)
		"hover":
			outcome = await _handle_hover(params)
		"type":
			outcome = await _handle_type(params)
		"key":
			outcome = await _handle_key(params)
		"scroll":
			outcome = await _handle_scroll(params)
		"drag":
			outcome = await _handle_drag(params)
		"wait_until":
			outcome = await _handle_wait_until(params)
		"get_property":
			outcome = _handle_get_property(params)
		"call":
			outcome = await _handle_call(params)
		"reload_scene":
			outcome = await _handle_reload_scene(params)
		"resize":
			outcome = await _handle_resize(params)
		"get_metrics":
			outcome = await _handle_get_metrics(params)
		"record_frames":
			outcome = await _handle_record_frames(params)
		"quit":
			_send_result(req_id, {"ok": true})
			_busy = false
			quit(0)
			return
		_:
			outcome = _err(ERR_METHOD_NOT_FOUND, "Unknown method: %s" % method)

	if outcome.has("error"):
		var err_obj: Dictionary = outcome["error"]
		_send_error(
			req_id,
			int(err_obj.get("code", ERR_INTERNAL)),
			str(err_obj.get("message", "Unknown error")),
			err_obj.get("data", null)
		)
	else:
		_send_result(req_id, outcome.get("result", {}))

	_busy = false


func _bootstrap_autoloads() -> void:
	for prop in ProjectSettings.get_property_list():
		if not (prop is Dictionary):
			continue
		var prop_dict: Dictionary = prop
		var prop_name: String = str(prop_dict.get("name", ""))
		if not prop_name.begins_with("autoload/"):
			continue
		var raw_val: Variant = ProjectSettings.get_setting(prop_name)
		if not (raw_val is String):
			continue
		var val: String = raw_val
		if not val.begins_with("*"):
			continue

		var autoload_name: String = prop_name.substr("autoload/".length())
		var res_path: String = val.substr(1)
		if root.get_node_or_null(NodePath(autoload_name)) != null:
			continue

		var res: Resource = ResourceLoader.load(res_path)
		if res == null:
			_bootstrap_warnings.append("Failed to load autoload '%s' from '%s'" % [autoload_name, res_path])
			continue

		if res is PackedScene:
			var packed: PackedScene = res
			var inst: Node = packed.instantiate()
			if inst == null:
				_bootstrap_warnings.append("Failed to instantiate autoload scene '%s' (%s)" % [autoload_name, res_path])
				continue
			inst.name = autoload_name
			root.add_child(inst)
		elif res is Script:
			var scr: Script = res
			if not scr.can_instantiate():
				_bootstrap_warnings.append("Autoload '%s' (%s) cannot be instantiated (unsupported script)" % [autoload_name, res_path])
				continue
			var obj: Variant = scr.new()
			if obj is Node:
				var node: Node = obj
				node.name = autoload_name
				root.add_child(node)
			else:
				if obj is Object and not (obj is RefCounted):
					(obj as Object).free()
				_bootstrap_warnings.append("Autoload '%s' (%s) did not instantiate to a Node" % [autoload_name, res_path])
		else:
			_bootstrap_warnings.append("Autoload '%s' (%s) has unsupported resource type '%s'" % [autoload_name, res_path, res.get_class()])


func _load_scene_sync(scene_path: String) -> String:
	var res: Resource = ResourceLoader.load(scene_path)
	if res == null:
		return "Failed to load scene resource: %s" % scene_path
	if not (res is PackedScene):
		return "Resource is not a PackedScene: %s" % scene_path
	var packed: PackedScene = res
	var instance: Node = packed.instantiate()
	if instance == null:
		return "Failed to instantiate scene: %s" % scene_path
	root.add_child(instance)
	current_scene = instance
	_current_scene_path = scene_path
	return ""


func _send_result(req_id: Variant, result: Variant) -> void:
	_send_json({
		"jsonrpc": "2.0",
		"id": req_id,
		"result": result,
	})


func _send_error(req_id: Variant, code: int, message: String, data: Variant) -> void:
	var err_dict: Dictionary = {
		"code": code,
		"message": message,
	}
	if data != null:
		err_dict["data"] = data
	_send_json({
		"jsonrpc": "2.0",
		"id": req_id,
		"error": err_dict,
	})


func _send_json(payload: Dictionary) -> void:
	if _peer == null or _peer.get_status() != StreamPeerTCP.STATUS_CONNECTED:
		return
	var line: String = JSON.stringify(payload) + "\n"
	var bytes: PackedByteArray = line.to_utf8_buffer()
	var offset: int = 0
	var total: int = bytes.size()
	while offset < total:
		var slice: PackedByteArray = bytes.slice(offset)
		var res: Array = _peer.put_partial_data(slice)
		var err: int = int(res[0])
		var sent: int = int(res[1])
		if err != OK:
			return
		if sent == 0:
			_peer.poll()
			if _peer.get_status() != StreamPeerTCP.STATUS_CONNECTED:
				return
			OS.delay_msec(1)
		else:
			offset += sent


func _ok(result: Variant) -> Dictionary:
	return {"result": result}


func _err(code: int, message: String, data: Variant = null) -> Dictionary:
	var d: Dictionary = {"code": code, "message": message}
	if data != null:
		d["data"] = data
	return {"error": d}


func _get_window_size() -> Array[int]:
	var sz: Vector2i = root.size
	if sz.x <= 0 or sz.y <= 0:
		sz = DisplayServer.window_get_size()
	return [sz.x, sz.y]


func _get_viewport_size() -> Array[int]:
	var vr: Rect2 = root.get_visible_rect()
	return [int(round(vr.size.x)), int(round(vr.size.y))]


func _get_focused_path() -> Variant:
	var focused: Control = root.gui_get_focus_owner()
	if focused != null and is_instance_valid(focused):
		return str(focused.get_path())
	return null


func _transform_rect_aabb(xform: Transform2D, rect: Rect2) -> Rect2:
	var p0: Vector2 = xform * rect.position
	var p1: Vector2 = xform * Vector2(rect.position.x + rect.size.x, rect.position.y)
	var p2: Vector2 = xform * Vector2(rect.position.x, rect.position.y + rect.size.y)
	var p3: Vector2 = xform * rect.end
	var min_x: float = minf(minf(p0.x, p1.x), minf(p2.x, p3.x))
	var min_y: float = minf(minf(p0.y, p1.y), minf(p2.y, p3.y))
	var max_x: float = maxf(maxf(p0.x, p1.x), maxf(p2.x, p3.x))
	var max_y: float = maxf(maxf(p0.y, p1.y), maxf(p2.y, p3.y))
	return Rect2(min_x, min_y, max_x - min_x, max_y - min_y)


func _control_logical_rect(c: Control) -> Rect2:
	var xform: Transform2D = c.get_global_transform_with_canvas()
	return _transform_rect_aabb(xform, Rect2(Vector2.ZERO, c.size))


func _control_screen_rect(c: Control) -> Rect2:
	# CanvasItem.get_screen_transform() does NOT include Viewport/Window
	# content_scale ("canvas_items") stretch transforms. Compose each owning
	# Viewport's get_final_transform() up to root so screen_rect matches
	# root window/PNG pixels and Input.parse_input_event() coordinates.
	var xform: Transform2D = c.get_global_transform_with_canvas()
	var vp: Viewport = c.get_viewport()
	while vp != null:
		xform = vp.get_final_transform() * xform
		if vp == root:
			break
		var parent_node: Node = vp.get_parent()
		if parent_node is SubViewportContainer:
			var svc: SubViewportContainer = parent_node
			var vp_size: Vector2 = vp.get_visible_rect().size
			if vp_size.x > 0.0 and vp_size.y > 0.0:
				var scale_vec := Vector2(svc.size.x / vp_size.x, svc.size.y / vp_size.y)
				xform = Transform2D.IDENTITY.scaled(scale_vec) * xform
			xform = svc.get_global_transform_with_canvas() * xform
			vp = svc.get_viewport()
		else:
			break
	return _transform_rect_aabb(xform, Rect2(Vector2.ZERO, c.size))


func _logical_to_screen_point(pt: Vector2) -> Vector2:
	return root.get_final_transform() * pt


func _rect_to_array(r: Rect2) -> Array[float]:
	return [
		snappedf(r.position.x, 0.01),
		snappedf(r.position.y, 0.01),
		snappedf(r.size.x, 0.01),
		snappedf(r.size.y, 0.01),
	]


func _is_node_visible_respecting_layers(node: Node) -> bool:
	var cur: Node = node
	while cur != null:
		if cur is CanvasItem and not (cur as CanvasItem).visible:
			return false
		if cur is CanvasLayer and not (cur as CanvasLayer).visible:
			return false
		if cur == root:
			break
		cur = cur.get_parent()
	if node is CanvasItem:
		return (node as CanvasItem).is_visible_in_tree()
	return true


func _is_control_disabled(c: Control) -> bool:
	if "disabled" in c:
		return bool(c.get("disabled"))
	if c is LineEdit:
		return not (c as LineEdit).editable
	if c is TextEdit:
		return not (c as TextEdit).editable
	return false


func _is_interactive_control(c: Control) -> bool:
	if (
		c is BaseButton
		or c is LineEdit
		or c is TextEdit
		or c is OptionButton
		or c is SpinBox
		or c is Slider
		or c is TabBar
		or c is ItemList
		or c is Tree
	):
		return true
	return c.mouse_filter != Control.MOUSE_FILTER_IGNORE and c.focus_mode != Control.FOCUS_NONE


func _is_leaf_ui_control(c: Control) -> bool:
	return (
		c is BaseButton
		or c is Label
		or c is RichTextLabel
		or c is LineEdit
		or c is TextEdit
		or c is SpinBox
		or c is Range
		or c is OptionButton
		or c is TabBar
		or c is ItemList
		or c is Tree
		or c is TextureRect
	)


func _is_leaf_interactive_or_text_control(c: Control) -> bool:
	return (
		c is BaseButton
		or c is Label
		or c is RichTextLabel
		or c is LineEdit
		or c is TextEdit
		or c is SpinBox
		or c is Range
		or c is OptionButton
		or c is TabBar
		or c is ItemList
		or c is Tree
	)


func _mouse_filter_name(mf: Control.MouseFilter) -> String:
	match mf:
		Control.MOUSE_FILTER_STOP:
			return "stop"
		Control.MOUSE_FILTER_PASS:
			return "pass"
		Control.MOUSE_FILTER_IGNORE:
			return "ignore"
		_:
			return "unknown"


func _extract_control_text(node: Node) -> String:
	if node is RichTextLabel:
		return (node as RichTextLabel).get_parsed_text()
	if node is Label:
		return (node as Label).text
	if node is Button:
		return (node as Button).text
	if node is LineEdit:
		return (node as LineEdit).text
	if node is TextEdit:
		return (node as TextEdit).text
	if "text" in node:
		var val: Variant = node.get("text")
		if val is String:
			return val
	return ""


func _has_text_property(node: Node) -> bool:
	return (
		node is RichTextLabel
		or node is Label
		or node is Button
		or node is LineEdit
		or node is TextEdit
		or "text" in node
	)


func _find_node(path_str: String) -> Node:
	if path_str.is_empty():
		return null
	if path_str.begins_with("%"):
		if current_scene != null and is_instance_valid(current_scene):
			var found: Node = current_scene.get_node_or_null(NodePath(path_str))
			if found != null:
				return found
		var target_name: String = path_str.substr(1)
		return _find_unique_name_recursive(root, target_name)

	if path_str.begins_with("/root"):
		return root.get_node_or_null(NodePath(path_str))

	var from_root: Node = root.get_node_or_null(NodePath(path_str))
	if from_root != null:
		return from_root
	if current_scene != null and is_instance_valid(current_scene):
		return current_scene.get_node_or_null(NodePath(path_str))
	return null


func _find_unique_name_recursive(node: Node, target_name: String) -> Node:
	if node.unique_name_in_owner and str(node.name) == target_name:
		return node
	for child in node.get_children():
		var res: Node = _find_unique_name_recursive(child, target_name)
		if res != null:
			return res
	return null


func _collect_visible_controls(node: Node, out: Array[Control]) -> void:
	if node is CanvasLayer and not (node as CanvasLayer).visible:
		return
	if node is CanvasItem and not (node as CanvasItem).visible:
		return
	if node is Control:
		var c: Control = node
		if c.is_visible_in_tree():
			out.append(c)
	for child in node.get_children():
		_collect_visible_controls(child, out)


func _resolve_control(params: Dictionary) -> Dictionary:
	var has_path: bool = params.has("node_path") and params["node_path"] != null and not str(params["node_path"]).is_empty()
	var has_text: bool = params.has("text") and params["text"] != null

	if has_path:
		var np: String = str(params["node_path"])
		var node: Node = _find_node(np)
		if node == null:
			return _err(ERR_NODE_NOT_FOUND, "Node not found: %s" % np)
		if not (node is Control):
			return _err(ERR_INVALID_NODE_TYPE, "Node is not a Control: %s (%s)" % [np, node.get_class()])
		return {"control": node}

	if has_text:
		var query: String = str(params["text"]).strip_edges()
		var match_mode: String = str(params.get("text_match", "exact"))
		if match_mode != "exact" and match_mode != "contains":
			return _err(ERR_INVALID_PARAMS, "Invalid text_match '%s'; expected 'exact' or 'contains'" % match_mode)

		var all_controls: Array[Control] = []
		_collect_visible_controls(root, all_controls)
		var matches: Array[Control] = []
		for c in all_controls:
			if not _has_text_property(c):
				continue
			var txt: String = _extract_control_text(c).strip_edges()
			if match_mode == "exact":
				if txt == query:
					matches.append(c)
			else:
				if not query.is_empty() and txt.contains(query):
					matches.append(c)

		if matches.is_empty():
			return _err(ERR_NODE_NOT_FOUND, "No visible Control matched text '%s' (%s)" % [query, match_mode])

		if matches.size() > 1:
			if params.has("match_index") and params["match_index"] != null:
				var idx: int = int(params["match_index"])
				if idx < 0 or idx >= matches.size():
					return _err(ERR_INVALID_PARAMS, "match_index %d out of range (0..%d)" % [idx, matches.size() - 1])
				return {"control": matches[idx]}
			var candidates: Array[String] = []
			var limit: int = mini(matches.size(), 10)
			for i in range(limit):
				candidates.append(str(matches[i].get_path()))
			return _err(
				ERR_AMBIGUOUS_SELECTOR,
				"Ambiguous text selector '%s': matched %d controls" % [query, matches.size()],
				{"candidates": candidates, "total_matches": matches.size()}
			)

		return {"control": matches[0]}

	return _err(ERR_INVALID_PARAMS, "Missing selector: provide node_path or text")


func _ensure_scrolled_into_view(c: Control) -> void:
	var scroll_ancestors: Array[ScrollContainer] = []
	var cur: Node = c.get_parent()
	while cur != null:
		if cur is ScrollContainer:
			scroll_ancestors.append(cur as ScrollContainer)
		if cur == root:
			break
		cur = cur.get_parent()

	if scroll_ancestors.is_empty():
		return

	scroll_ancestors.reverse()
	for sc in scroll_ancestors:
		sc.ensure_control_visible(c)
	await process_frame
	await process_frame


func _clipped_screen_rect(c: Control) -> Rect2:
	var r: Rect2 = _control_screen_rect(c)
	var cur: Node = c.get_parent()
	while cur != null:
		if cur is Control:
			var p: Control = cur
			if p is ScrollContainer or p.clip_contents:
				r = r.intersection(_control_screen_rect(p))
		if cur == root:
			break
		cur = cur.get_parent()
	return r


func _collect_draw_ordered_controls(
	node: Node,
	layer: int,
	parent_z: int,
	out: Array[Dictionary],
	counter: Array[int]
) -> void:
	if node is CanvasLayer:
		var cl: CanvasLayer = node
		if not cl.visible:
			return
		layer = cl.layer
		parent_z = 0
	elif node is CanvasItem:
		var ci: CanvasItem = node
		if not ci.visible:
			return
		var eff_z: int = ci.z_index if not ci.z_as_relative else parent_z + ci.z_index
		parent_z = eff_z
		if ci is Control:
			var c: Control = ci
			if c.is_visible_in_tree():
				var idx: int = counter[0]
				counter[0] = idx + 1
				out.append({
					"control": c,
					"layer": layer,
					"z": eff_z,
					"order": idx,
				})

	for child in node.get_children():
		_collect_draw_ordered_controls(child, layer, parent_z, out, counter)


func _is_ancestor_or_descendant(a: Node, b: Node) -> bool:
	return a.is_ancestor_of(b) or b.is_ancestor_of(a)


func _find_occluder(target: Control, screen_point: Vector2) -> Control:
	var items: Array[Dictionary] = []
	var counter: Array[int] = [0]
	_collect_draw_ordered_controls(root, 0, 0, items, counter)
	items.sort_custom(func(a: Dictionary, b: Dictionary) -> bool:
		if int(a["layer"]) != int(b["layer"]):
			return int(a["layer"]) < int(b["layer"])
		if int(a["z"]) != int(b["z"]):
			return int(a["z"]) < int(b["z"])
		return int(a["order"]) < int(b["order"])
	)

	for i in range(items.size() - 1, -1, -1):
		var c: Control = items[i]["control"]
		if c == target:
			return null
		if _is_ancestor_or_descendant(c, target):
			continue
		if c.mouse_filter != Control.MOUSE_FILTER_STOP:
			continue
		var rect: Rect2 = _clipped_screen_rect(c)
		if rect.size.x > 0.0 and rect.size.y > 0.0 and rect.has_point(screen_point):
			return c
	return null


func _serialize_control(c: Control) -> Dictionary:
	return {
		"path": str(c.get_path()),
		"name": str(c.name),
		"class": c.get_class(),
		"text": _extract_control_text(c),
		"visible": c.is_visible_in_tree(),
		"disabled": _is_control_disabled(c),
		"focused": c.has_focus(),
		"mouse_filter": _mouse_filter_name(c.mouse_filter),
		"logical_rect": _rect_to_array(_control_logical_rect(c)),
		"screen_rect": _rect_to_array(_control_screen_rect(c)),
		"children": [],
	}


func _walk_ui_tree(
	node: Node,
	only_visible: bool,
	interactive_only: bool,
	depth: int,
	max_depth: int,
	text_filter: String = "",
	name_filter: String = "",
	max_nodes: int = -1,
	state: Dictionary = {}
) -> Array[Dictionary]:
	var results: Array[Dictionary] = []
	if depth > max_depth:
		return results
	if only_visible:
		if node is CanvasLayer and not (node as CanvasLayer).visible:
			return results
		if node is CanvasItem and not (node as CanvasItem).visible:
			return results

	if node is Control:
		var c: Control = node
		if only_visible and not c.is_visible_in_tree():
			return results

		var matches_interactive: bool = (not interactive_only) or _is_interactive_control(c)
		var matches_text: bool = text_filter.is_empty() or _extract_control_text(c).to_lower().contains(text_filter)
		var matches_name: bool = name_filter.is_empty() or str(c.name).to_lower().contains(name_filter)
		var include_self: bool = matches_interactive and matches_text and matches_name

		if include_self:
			if max_nodes > 0 and int(state.get("count", 0)) >= max_nodes:
				state["truncated"] = true
				return results
			state["count"] = int(state.get("count", 0)) + 1

		var child_entries: Array[Dictionary] = []
		if depth < max_depth:
			for child in c.get_children():
				child_entries.append_array(
					_walk_ui_tree(
						child,
						only_visible,
						interactive_only,
						depth + 1,
						max_depth,
						text_filter,
						name_filter,
						max_nodes,
						state
					)
				)
				if max_nodes > 0 and bool(state.get("truncated", false)):
					break

		if not include_self:
			return child_entries

		var entry: Dictionary = _serialize_control(c)
		entry["children"] = child_entries
		results.append(entry)
		return results

	for child in node.get_children():
		results.append_array(
			_walk_ui_tree(
				child,
				only_visible,
				interactive_only,
				depth + 1,
				max_depth,
				text_filter,
				name_filter,
				max_nodes,
				state
			)
		)
		if max_nodes > 0 and bool(state.get("truncated", false)):
			break
	return results


func _handle_get_ui_tree(params: Dictionary) -> Dictionary:
	var root_path: String = str(params.get("root_path", "/root"))
	var only_visible: bool = bool(params.get("only_visible", true))
	var interactive_only: bool = bool(params.get("interactive_only", false))
	var max_depth: int = int(params.get("max_depth", 12))
	var text_filter: String = ""
	if params.has("text_filter") and params["text_filter"] != null:
		text_filter = str(params["text_filter"]).to_lower()
	var name_filter: String = ""
	if params.has("name_filter") and params["name_filter"] != null:
		name_filter = str(params["name_filter"]).to_lower()
	var max_nodes: int = -1
	if params.has("max_nodes") and params["max_nodes"] != null:
		max_nodes = int(params["max_nodes"])
		if max_nodes < 1:
			return _err(ERR_INVALID_PARAMS, "max_nodes must be >= 1")

	var root_node: Node = _find_node(root_path)
	if root_node == null:
		return _err(ERR_NODE_NOT_FOUND, "root_path not found: %s" % root_path)

	var state: Dictionary = {"count": 0, "truncated": false}
	var tree_val: Variant = null
	if root_node is Control:
		var entries: Array[Dictionary] = _walk_ui_tree(
			root_node,
			only_visible,
			interactive_only,
			0,
			max_depth,
			text_filter,
			name_filter,
			max_nodes,
			state
		)
		if entries.size() == 1:
			tree_val = entries[0]
		else:
			tree_val = {
				"path": str(root_node.get_path()),
				"name": str(root_node.name),
				"class": root_node.get_class(),
				"visible": _is_node_visible_respecting_layers(root_node),
				"children": entries,
			}
	else:
		var child_entries: Array[Dictionary] = []
		for child in root_node.get_children():
			child_entries.append_array(
				_walk_ui_tree(
					child,
					only_visible,
					interactive_only,
					1,
					max_depth,
					text_filter,
					name_filter,
					max_nodes,
					state
				)
			)
			if max_nodes > 0 and bool(state.get("truncated", false)):
				break
		tree_val = {
			"path": str(root_node.get_path()),
			"name": str(root_node.name),
			"class": root_node.get_class(),
			"visible": _is_node_visible_respecting_layers(root_node),
			"children": child_entries,
		}

	return _ok({
		"window_size": _get_window_size(),
		"viewport_size": _get_viewport_size(),
		"focused_path": _get_focused_path(),
		"truncated": bool(state["truncated"]),
		"tree": tree_val,
	})


func _vec3_to_array(v: Vector3) -> Array[float]:
	return [v.x, v.y, v.z]


func _transform_aabb_world(xform: Transform3D, local_aabb: AABB) -> AABB:
	var p: Vector3 = local_aabb.position
	var e: Vector3 = local_aabb.position + local_aabb.size
	var corners: Array[Vector3] = [
		Vector3(p.x, p.y, p.z),
		Vector3(e.x, p.y, p.z),
		Vector3(p.x, e.y, p.z),
		Vector3(e.x, e.y, p.z),
		Vector3(p.x, p.y, e.z),
		Vector3(e.x, p.y, e.z),
		Vector3(p.x, e.y, e.z),
		Vector3(e.x, e.y, e.z),
	]
	var first_world: Vector3 = xform * corners[0]
	var min_v: Vector3 = first_world
	var max_v: Vector3 = first_world
	for i in range(1, corners.size()):
		var w: Vector3 = xform * corners[i]
		min_v = Vector3(minf(min_v.x, w.x), minf(min_v.y, w.y), minf(min_v.z, w.z))
		max_v = Vector3(maxf(max_v.x, w.x), maxf(max_v.y, w.y), maxf(max_v.z, w.z))
	return AABB(min_v, max_v - min_v)


func _collect_subtree_world_aabb(node: Node, state: Dictionary) -> void:
	if node is VisualInstance3D:
		var vi: VisualInstance3D = node
		var local_aabb: AABB = vi.get_aabb()
		if local_aabb.size != Vector3.ZERO:
			var world_aabb: AABB = _transform_aabb_world(vi.global_transform, local_aabb)
			var w_end: Vector3 = world_aabb.position + world_aabb.size
			if not bool(state["valid"]):
				state["valid"] = true
				state["min_v"] = world_aabb.position
				state["max_v"] = w_end
			else:
				var cur_min: Vector3 = state["min_v"]
				var cur_max: Vector3 = state["max_v"]
				state["min_v"] = Vector3(
					minf(cur_min.x, world_aabb.position.x),
					minf(cur_min.y, world_aabb.position.y),
					minf(cur_min.z, world_aabb.position.z)
				)
				state["max_v"] = Vector3(
					maxf(cur_max.x, w_end.x),
					maxf(cur_max.y, w_end.y),
					maxf(cur_max.z, w_end.z)
				)
	for child in node.get_children():
		_collect_subtree_world_aabb(child, state)


func _compute_subtree_world_aabb(node: Node) -> Dictionary:
	var state: Dictionary = {
		"valid": false,
		"min_v": Vector3.ZERO,
		"max_v": Vector3.ZERO,
	}
	_collect_subtree_world_aabb(node, state)
	if not bool(state["valid"]):
		return {"valid": false, "aabb": AABB()}
	var min_v: Vector3 = state["min_v"]
	var max_v: Vector3 = state["max_v"]
	return {"valid": true, "aabb": AABB(min_v, max_v - min_v)}


func _camera_projection_name(proj: Camera3D.ProjectionType) -> String:
	match proj:
		Camera3D.PROJECTION_PERSPECTIVE:
			return "perspective"
		Camera3D.PROJECTION_ORTHOGONAL:
			return "orthogonal"
		Camera3D.PROJECTION_FRUSTUM:
			return "frustum"
		_:
			return "unknown"


func _serialize_scene_node(node: Node) -> Dictionary:
	var entry: Dictionary = {
		"path": str(node.get_path()),
		"name": str(node.name),
		"class": node.get_class(),
		"children": [],
	}
	if node is Node3D:
		var n3d: Node3D = node
		entry["visible"] = n3d.is_visible_in_tree()
		entry["global_position"] = _vec3_to_array(n3d.global_position)
		entry["global_rotation_deg"] = _vec3_to_array(n3d.global_rotation_degrees)
		entry["scale"] = _vec3_to_array(n3d.scale)
	elif node is CanvasItem:
		entry["visible"] = (node as CanvasItem).is_visible_in_tree()
	elif node is CanvasLayer:
		entry["visible"] = (node as CanvasLayer).visible

	if node is VisualInstance3D:
		var vi: VisualInstance3D = node
		var world_aabb: AABB = _transform_aabb_world(vi.global_transform, vi.get_aabb())
		entry["aabb"] = {
			"position": _vec3_to_array(world_aabb.position),
			"size": _vec3_to_array(world_aabb.size),
			"center": _vec3_to_array(world_aabb.get_center()),
		}

	if node is Camera3D:
		var cam: Camera3D = node
		entry["current"] = cam.current
		entry["fov"] = cam.fov
		entry["near"] = cam.near
		entry["far"] = cam.far
		entry["projection"] = _camera_projection_name(cam.projection)

	return entry


func _walk_scene_tree(
	node: Node,
	depth: int,
	max_depth: int,
	node_type: String,
	name_filter: String,
	max_nodes: int,
	state: Dictionary
) -> Array[Dictionary]:
	var results: Array[Dictionary] = []
	if depth > max_depth:
		return results

	var matches_type: bool = node_type.is_empty() or node.is_class(node_type)
	var matches_name: bool = name_filter.is_empty() or str(node.name).to_lower().contains(name_filter)
	var include_self: bool = matches_type and matches_name

	if include_self:
		if int(state.get("count", 0)) >= max_nodes:
			state["truncated"] = true
			return results
		state["count"] = int(state.get("count", 0)) + 1

	var child_entries: Array[Dictionary] = []
	if depth < max_depth:
		for child in node.get_children():
			child_entries.append_array(
				_walk_scene_tree(
					child,
					depth + 1,
					max_depth,
					node_type,
					name_filter,
					max_nodes,
					state
				)
			)
			if bool(state.get("truncated", false)):
				break

	if not include_self:
		return child_entries

	var entry: Dictionary = _serialize_scene_node(node)
	entry["children"] = child_entries
	results.append(entry)
	return results


func _handle_get_scene_tree(params: Dictionary) -> Dictionary:
	var root_path: String = "/root"
	if params.has("root_path") and params["root_path"] != null:
		var rp: String = str(params["root_path"]).strip_edges()
		if not rp.is_empty():
			root_path = rp

	var max_depth: int = int(params.get("max_depth", 12))
	if max_depth < 1:
		return _err(ERR_INVALID_PARAMS, "max_depth must be >= 1")

	var max_nodes: int = 250
	if params.has("max_nodes") and params["max_nodes"] != null:
		max_nodes = int(params["max_nodes"])
		if max_nodes < 1:
			return _err(ERR_INVALID_PARAMS, "max_nodes must be >= 1")

	var node_type: String = ""
	if params.has("node_type") and params["node_type"] != null:
		node_type = str(params["node_type"]).strip_edges()

	var name_filter: String = ""
	if params.has("name_filter") and params["name_filter"] != null:
		name_filter = str(params["name_filter"]).to_lower()

	var root_node: Node = _find_node(root_path)
	if root_node == null:
		return _err(ERR_NODE_NOT_FOUND, "root_path not found: %s" % root_path)

	var state: Dictionary = {"count": 0, "truncated": false}
	var entries: Array[Dictionary] = _walk_scene_tree(
		root_node,
		0,
		max_depth,
		node_type,
		name_filter,
		max_nodes,
		state
	)

	var tree_val: Dictionary = {}
	if entries.size() == 1 and str(entries[0].get("path", "")) == str(root_node.get_path()):
		tree_val = entries[0]
	else:
		tree_val = _serialize_scene_node(root_node)
		tree_val["children"] = entries

	return _ok({
		"truncated": bool(state["truncated"]),
		"tree": tree_val,
	})


func _is_rect_in_viewport(r: Rect2, win_w: float, win_h: float) -> bool:
	return (
		r.position.x >= -VIEWPORT_TOLERANCE_PX
		and r.position.y >= -VIEWPORT_TOLERANCE_PX
		and r.end.x <= win_w + VIEWPORT_TOLERANCE_PX
		and r.end.y <= win_h + VIEWPORT_TOLERANCE_PX
	)


func _has_in_bounds_clipping_ancestor(c: Control, win_w: float, win_h: float) -> bool:
	var cur: Node = c.get_parent()
	while cur != null:
		if cur is Control:
			var p: Control = cur
			if p is ScrollContainer or p.clip_contents:
				if _is_rect_in_viewport(_control_screen_rect(p), win_w, win_h):
					return true
		if cur == root:
			break
		cur = cur.get_parent()
	return false


func _detect_text_overflow(c: Control) -> String:
	if c is Label:
		var lbl: Label = c
		if lbl.text.is_empty():
			return ""
		if lbl.autowrap_mode == TextServer.AUTOWRAP_OFF:
			var font: Font = lbl.get_theme_font("font")
			var font_size: int = lbl.get_theme_font_size("font_size")
			var text_w: float = 0.0
			if font != null:
				text_w = font.get_string_size(lbl.text, HORIZONTAL_ALIGNMENT_LEFT, -1.0, font_size).x
			var min_w: float = maxf(lbl.get_minimum_size().x, text_w)
			if min_w > lbl.size.x + 1.0:
				return "Label text width %.1fpx exceeds control width %.1fpx" % [min_w, lbl.size.x]
		else:
			if lbl.get_visible_line_count() < lbl.get_line_count():
				return "Label wrapped text (%d lines) exceeds visible lines (%d)" % [lbl.get_line_count(), lbl.get_visible_line_count()]
			if lbl.get_minimum_size().y > lbl.size.y + 1.0:
				return "Label height %.1fpx exceeds control height %.1fpx" % [lbl.get_minimum_size().y, lbl.size.y]
	elif c is Button:
		var btn: Button = c
		if btn.text.is_empty():
			return ""
		var font: Font = btn.get_theme_font("font")
		var font_size: int = btn.get_theme_font_size("font_size")
		var text_w: float = 0.0
		if font != null:
			text_w = font.get_string_size(btn.text, HORIZONTAL_ALIGNMENT_LEFT, -1.0, font_size).x
		var min_w: float = maxf(btn.get_minimum_size().x, text_w)
		if min_w > btn.size.x + 1.0:
			return "Button text width %.1fpx exceeds control width %.1fpx" % [min_w, btn.size.x]
	elif c is RichTextLabel:
		var rtl: RichTextLabel = c
		if rtl.text.is_empty():
			return ""
		if not rtl.scroll_active and rtl.get_content_height() > int(round(rtl.size.y)) + 1:
			return "RichTextLabel content height %dpx exceeds control height %.1fpx" % [rtl.get_content_height(), rtl.size.y]
	return ""


func _handle_audit_layout(params: Dictionary) -> Dictionary:
	var root_path: String = str(params.get("root_path", "/root"))
	var root_node: Node = _find_node(root_path)
	if root_node == null:
		return _err(ERR_NODE_NOT_FOUND, "root_path not found: %s" % root_path)

	var default_checks: Array[String] = ["out_of_viewport", "sibling_overlap", "zero_size_visible", "text_overflow"]
	var enabled_checks: Dictionary = {}
	if params.has("checks") and params["checks"] is Array:
		for item in (params["checks"] as Array):
			enabled_checks[str(item)] = true
	else:
		for chk in default_checks:
			enabled_checks[chk] = true

	var win_sz: Array[int] = _get_window_size()
	var win_w: float = float(win_sz[0])
	var win_h: float = float(win_sz[1])

	var controls: Array[Control] = []
	_collect_visible_controls(root_node, controls)

	var issues: Array[Dictionary] = []
	var by_type: Dictionary = {
		"out_of_viewport": 0,
		"sibling_overlap": 0,
		"zero_size_visible": 0,
		"text_overflow": 0,
	}

	var parent_groups: Dictionary = {}
	for c in controls:
		var srect: Rect2 = _control_screen_rect(c)
		var cpath: String = str(c.get_path())

		if enabled_checks.get("out_of_viewport", false):
			if srect.size.x > 0.0 and srect.size.y > 0.0:
				if not _is_rect_in_viewport(srect, win_w, win_h):
					if not _has_in_bounds_clipping_ancestor(c, win_w, win_h):
						issues.append({
							"type": "out_of_viewport",
							"severity": "error",
							"node_path": cpath,
							"rect": _rect_to_array(srect),
							"detail": "Control screen_rect %s extends outside viewport [0, 0, %d, %d]" % [_rect_to_array(srect), win_sz[0], win_sz[1]],
						})
						by_type["out_of_viewport"] = int(by_type["out_of_viewport"]) + 1

		if enabled_checks.get("zero_size_visible", false) and _is_leaf_ui_control(c):
			if c.size.x <= 0.0 or c.size.y <= 0.0:
				issues.append({
					"type": "zero_size_visible",
					"severity": "error",
					"node_path": cpath,
					"rect": _rect_to_array(srect),
					"detail": "Visible leaf Control has non-positive size [%.1f, %.1f]" % [c.size.x, c.size.y],
				})
				by_type["zero_size_visible"] = int(by_type["zero_size_visible"]) + 1

		if enabled_checks.get("text_overflow", false):
			var overflow_detail: String = _detect_text_overflow(c)
			if not overflow_detail.is_empty():
				issues.append({
					"type": "text_overflow",
					"severity": "warning",
					"node_path": cpath,
					"rect": _rect_to_array(srect),
					"detail": overflow_detail,
				})
				by_type["text_overflow"] = int(by_type["text_overflow"]) + 1

		if enabled_checks.get("sibling_overlap", false):
			var parent: Node = c.get_parent()
			if parent != null and _is_leaf_interactive_or_text_control(c):
				var pid: int = parent.get_instance_id()
				if not parent_groups.has(pid):
					var arr: Array[Control] = []
					parent_groups[pid] = arr
				(parent_groups[pid] as Array[Control]).append(c)

	if enabled_checks.get("sibling_overlap", false):
		for pid in parent_groups.keys():
			var siblings: Array[Control] = parent_groups[pid]
			if siblings.size() < 2:
				continue
			var parent_node: Node = siblings[0].get_parent()
			if parent_node is PanelContainer or parent_node is CenterContainer or parent_node is AspectRatioContainer:
				continue
			for i in range(siblings.size()):
				var a: Control = siblings[i]
				var ra: Rect2 = _control_screen_rect(a)
				if ra.size.x <= 0.0 or ra.size.y <= 0.0:
					continue
				for j in range(i + 1, siblings.size()):
					var b: Control = siblings[j]
					var rb: Rect2 = _control_screen_rect(b)
					if rb.size.x <= 0.0 or rb.size.y <= 0.0:
						continue
					var inter: Rect2 = ra.intersection(rb)
					if inter.size.x > OVERLAP_MIN_PX and inter.size.y > OVERLAP_MIN_PX:
						issues.append({
							"type": "sibling_overlap",
							"severity": "warning",
							"node_path": str(a.get_path()),
							"other_node_path": str(b.get_path()),
							"rect": _rect_to_array(inter),
							"detail": "Siblings overlap by [%.1f, %.1f]px" % [inter.size.x, inter.size.y],
						})
						by_type["sibling_overlap"] = int(by_type["sibling_overlap"]) + 1

	return _ok({
		"summary": {
			"total": issues.size(),
			"by_type": by_type,
		},
		"issues": issues,
	})


func _handle_screenshot(params: Dictionary) -> Dictionary:
	var output_path: String = str(params.get("output_path", "")).strip_edges()
	if output_path.is_empty():
		return _err(ERR_INVALID_PARAMS, "output_path is required")

	var padding_px: int = int(params.get("padding_px", 8))
	var settle_frames: int = maxi(0, int(params.get("settle_frames", 1)))
	var node_path: String = str(params.get("node_path", "")).strip_edges()

	var crop_control: Control = null
	if not node_path.is_empty():
		var target: Node = _find_node(node_path)
		if target == null:
			return _err(ERR_NODE_NOT_FOUND, "node_path not found: %s" % node_path)
		if not (target is Control):
			return _err(ERR_INVALID_NODE_TYPE, "node_path is not a Control: %s (%s)" % [node_path, target.get_class()])
		crop_control = target

	for _i in range(settle_frames):
		await process_frame
	await RenderingServer.frame_post_draw

	var tex: ViewportTexture = root.get_texture()
	if tex == null:
		return _err(ERR_CAPTURE_FAILED, "root viewport texture is null")
	var img: Image = tex.get_image()
	if img == null or img.is_empty():
		return _err(ERR_CAPTURE_FAILED, "failed to read image from root viewport texture")

	var full_w: int = img.get_width()
	var full_h: int = img.get_height()
	var crop_rect_json: Variant = null

	if crop_control != null:
		var srect: Rect2 = _control_screen_rect(crop_control)
		var viewport_rect: Rect2 = root.get_visible_rect()
		var scale_x: float = float(full_w) / maxf(viewport_rect.size.x, 1.0)
		var scale_y: float = float(full_h) / maxf(viewport_rect.size.y, 1.0)
		var scale: Vector2 = Vector2(scale_x, scale_y)
		var pixel_rect: Rect2 = Rect2(srect.position * scale, srect.size * scale)
		var padded: Rect2 = pixel_rect.grow(float(padding_px))
		var bounds: Rect2 = Rect2(0.0, 0.0, float(full_w), float(full_h))
		var clipped: Rect2 = padded.intersection(bounds)
		if clipped.size.x < 1.0 or clipped.size.y < 1.0:
			return _err(ERR_CROP_OUTSIDE, "Target node rect %s is outside captured image %dx%d" % [_rect_to_array(srect), full_w, full_h])
		var rx: int = clampi(int(floor(clipped.position.x)), 0, full_w - 1)
		var ry: int = clampi(int(floor(clipped.position.y)), 0, full_h - 1)
		var rw: int = clampi(int(ceil(clipped.end.x)) - rx, 1, full_w - rx)
		var rh: int = clampi(int(ceil(clipped.end.y)) - ry, 1, full_h - ry)
		var crop_i := Rect2i(rx, ry, rw, rh)
		img = img.get_region(crop_i)
		crop_rect_json = [rx, ry, rw, rh]

	var save_err: Error = _save_image_png(img, output_path)
	if save_err != OK:
		return _err(ERR_SAVE_FAILED, "Failed to save screenshot PNG to '%s' (error %d)" % [output_path, save_err])

	return _ok({
		"path": output_path,
		"image_size": [img.get_width(), img.get_height()],
		"viewport_size": _get_viewport_size(),
		"window_size": _get_window_size(),
		"crop_rect": crop_rect_json,
	})


func _save_image_png(img: Image, output_path: String) -> Error:
	var base_dir: String = output_path.get_base_dir()
	if not base_dir.is_empty():
		DirAccess.make_dir_recursive_absolute(base_dir)
	return img.save_png(output_path)


func _handle_inspect_3d(params: Dictionary) -> Dictionary:
	var output_path: String = str(params.get("output_path", "")).strip_edges()
	if output_path.is_empty():
		return _err(ERR_INVALID_PARAMS, "output_path is required")

	var node_path: String = ""
	if params.has("node_path") and params["node_path"] != null:
		node_path = str(params["node_path"]).strip_edges()
	var has_node_path: bool = not node_path.is_empty()
	var has_target: bool = params.has("target") and params["target"] != null

	if not has_node_path and not has_target:
		return _err(ERR_INVALID_PARAMS, "inspect_3d requires node_path or target")

	var target_vec: Vector3 = Vector3.ZERO
	var auto_distance: float = 3.0

	if has_node_path:
		var target_node: Node = _find_node(node_path)
		if target_node == null:
			return _err(ERR_NODE_NOT_FOUND, "node_path not found: %s" % node_path)
		if not (target_node is Node3D):
			return _err(ERR_INVALID_NODE_TYPE, "node_path is not a Node3D: %s (%s)" % [node_path, target_node.get_class()])
		var n3d: Node3D = target_node
		var aabb_res: Dictionary = _compute_subtree_world_aabb(n3d)
		if bool(aabb_res.get("valid", false)):
			var aabb: AABB = aabb_res["aabb"]
			target_vec = aabb.get_center()
			auto_distance = maxf(aabb.size.length() * 1.4, 0.25)
		else:
			target_vec = n3d.global_position
			auto_distance = 3.0

	if has_target:
		var raw_target: Variant = params["target"]
		if not (raw_target is Array) or (raw_target as Array).size() != 3:
			return _err(ERR_INVALID_PARAMS, "target must be a 3-element numeric array [x, y, z]")
		var arr: Array = raw_target
		var coords: Array[float] = []
		for item in arr:
			if not (item is int or item is float):
				return _err(ERR_INVALID_PARAMS, "target elements must be finite numbers")
			var val: float = float(item)
			if not is_finite(val):
				return _err(ERR_INVALID_PARAMS, "target elements must be finite numbers")
			coords.append(val)
		target_vec = Vector3(coords[0], coords[1], coords[2])

	var distance: float = auto_distance
	if params.has("distance") and params["distance"] != null:
		var raw_dist: Variant = params["distance"]
		if not (raw_dist is int or raw_dist is float) or not is_finite(float(raw_dist)):
			return _err(ERR_INVALID_PARAMS, "distance must be a finite number > 0")
		distance = float(raw_dist)
		if distance <= 0.0:
			return _err(ERR_INVALID_PARAMS, "distance must be > 0")

	var yaw_deg: float = 35.0
	if params.has("yaw_deg") and params["yaw_deg"] != null:
		var raw_yaw: Variant = params["yaw_deg"]
		if not (raw_yaw is int or raw_yaw is float) or not is_finite(float(raw_yaw)):
			return _err(ERR_INVALID_PARAMS, "yaw_deg must be a finite number")
		yaw_deg = float(raw_yaw)

	var pitch_deg: float = 25.0
	if params.has("pitch_deg") and params["pitch_deg"] != null:
		var raw_pitch: Variant = params["pitch_deg"]
		if not (raw_pitch is int or raw_pitch is float) or not is_finite(float(raw_pitch)):
			return _err(ERR_INVALID_PARAMS, "pitch_deg must be a finite number")
		pitch_deg = clampf(float(raw_pitch), -89.9, 89.9)

	var fov: float = 50.0
	if params.has("fov") and params["fov"] != null:
		var raw_fov: Variant = params["fov"]
		if not (raw_fov is int or raw_fov is float) or not is_finite(float(raw_fov)):
			return _err(ERR_INVALID_PARAMS, "fov must be a finite number in (1.0, 179.0)")
		fov = float(raw_fov)
		if fov <= 1.0 or fov >= 179.0:
			return _err(ERR_INVALID_PARAMS, "fov must be strictly between 1.0 and 179.0")

	var near: float = 0.05
	if params.has("near") and params["near"] != null:
		var raw_near: Variant = params["near"]
		if not (raw_near is int or raw_near is float) or not is_finite(float(raw_near)):
			return _err(ERR_INVALID_PARAMS, "near must be a finite number > 0")
		near = float(raw_near)
		if near <= 0.0:
			return _err(ERR_INVALID_PARAMS, "near must be > 0")

	var far: float = 4000.0
	if params.has("far") and params["far"] != null:
		var raw_far: Variant = params["far"]
		if not (raw_far is int or raw_far is float) or not is_finite(float(raw_far)):
			return _err(ERR_INVALID_PARAMS, "far must be a finite number > near")
		far = float(raw_far)
	if far <= near:
		return _err(ERR_INVALID_PARAMS, "far must be > near")

	var hide_ui: bool = bool(params.get("hide_ui", false))
	var settle_frames: int = maxi(0, int(params.get("settle_frames", 1)))

	var yaw_rad: float = deg_to_rad(yaw_deg)
	var pitch_rad: float = deg_to_rad(pitch_deg)
	var offset: Vector3 = Vector3(
		cos(pitch_rad) * sin(yaw_rad),
		sin(pitch_rad),
		cos(pitch_rad) * cos(yaw_rad)
	) * distance
	var cam_pos: Vector3 = target_vec + offset

	var up_vec: Vector3 = Vector3.UP
	if absf(pitch_deg) >= 89.0:
		up_vec = Vector3(-sin(yaw_rad), 0.0, -cos(yaw_rad)).normalized()

	var prev_cam: Camera3D = root.get_camera_3d()
	var prev_cam_path: Variant = str(prev_cam.get_path()) if prev_cam != null and is_instance_valid(prev_cam) else null

	var saved_ui_visibility: Array[Dictionary] = []
	if hide_ui:
		if current_scene != null and is_instance_valid(current_scene):
			for child in current_scene.get_children():
				if child is CanvasLayer:
					var cl: CanvasLayer = child
					saved_ui_visibility.append({"node": cl, "visible": cl.visible})
					cl.visible = false
				elif child is Control:
					var ctrl: Control = child
					saved_ui_visibility.append({"node": ctrl, "visible": ctrl.visible})
					ctrl.visible = false
		for child in root.get_children():
			if child == current_scene:
				continue
			if child is CanvasLayer:
				var cl_root: CanvasLayer = child
				saved_ui_visibility.append({"node": cl_root, "visible": cl_root.visible})
				cl_root.visible = false

	var inspect_cam := Camera3D.new()
	inspect_cam.name = "__mcp_inspect_cam"
	inspect_cam.fov = fov
	inspect_cam.near = near
	inspect_cam.far = far
	root.add_child(inspect_cam)
	inspect_cam.global_position = cam_pos
	inspect_cam.look_at(target_vec, up_vec)
	inspect_cam.current = true

	for _i in range(settle_frames):
		await process_frame
	await RenderingServer.frame_post_draw

	var err_outcome: Dictionary = {}
	var captured_size: Array[int] = [0, 0]
	var tex: ViewportTexture = root.get_texture()
	if tex == null:
		err_outcome = _err(ERR_CAPTURE_FAILED, "root viewport texture is null")
	else:
		var img: Image = tex.get_image()
		if img == null or img.is_empty():
			err_outcome = _err(ERR_CAPTURE_FAILED, "failed to read image from root viewport texture")
		else:
			var save_err: Error = _save_image_png(img, output_path)
			if save_err != OK:
				err_outcome = _err(ERR_SAVE_FAILED, "Failed to save inspect_3d PNG to '%s' (error %d)" % [output_path, save_err])
			else:
				captured_size = [img.get_width(), img.get_height()]

	# Unconditional cleanup before returning (even if capture/save fails).
	if prev_cam != null and is_instance_valid(prev_cam):
		prev_cam.current = true
	for entry in saved_ui_visibility:
		var ui_node: Node = entry["node"]
		if ui_node != null and is_instance_valid(ui_node):
			if ui_node is CanvasLayer:
				(ui_node as CanvasLayer).visible = bool(entry["visible"])
			elif ui_node is Control:
				(ui_node as Control).visible = bool(entry["visible"])
	if is_instance_valid(inspect_cam):
		if inspect_cam.get_parent() != null:
			inspect_cam.get_parent().remove_child(inspect_cam)
		inspect_cam.free()
	await process_frame

	if not err_outcome.is_empty():
		return err_outcome

	return _ok({
		"path": output_path,
		"image_size": captured_size,
		"target": _vec3_to_array(target_vec),
		"camera_position": _vec3_to_array(cam_pos),
		"distance": distance,
		"yaw_deg": yaw_deg,
		"pitch_deg": pitch_deg,
		"fov": fov,
		"near": near,
		"restored_camera_path": prev_cam_path,
	})


func _parse_mouse_button(name: String) -> int:
	match name.to_lower():
		"left":
			return MOUSE_BUTTON_LEFT
		"right":
			return MOUSE_BUTTON_RIGHT
		"middle":
			return MOUSE_BUTTON_MIDDLE
		_:
			return -1


func _mouse_button_mask_for(btn: int) -> int:
	match btn:
		MOUSE_BUTTON_LEFT:
			return MOUSE_BUTTON_MASK_LEFT
		MOUSE_BUTTON_RIGHT:
			return MOUSE_BUTTON_MASK_RIGHT
		MOUSE_BUTTON_MIDDLE:
			return MOUSE_BUTTON_MASK_MIDDLE
		_:
			return 0


func _apply_modifiers(ev: InputEventWithModifiers, modifiers: Variant) -> void:
	if not (modifiers is Array):
		return
	for raw_mod in (modifiers as Array):
		match str(raw_mod).to_lower():
			"ctrl", "control":
				ev.ctrl_pressed = true
			"shift":
				ev.shift_pressed = true
			"alt":
				ev.alt_pressed = true
			"meta", "cmd", "super":
				ev.meta_pressed = true


func _resolve_point(x: float, y: float, coord_space: String) -> Dictionary:
	if coord_space == "screen":
		return {"pos": Vector2(x, y)}
	if coord_space == "logical":
		return {"pos": _logical_to_screen_point(Vector2(x, y))}
	return _err(ERR_INVALID_PARAMS, "Invalid coordinate_space '%s'; expected 'screen' or 'logical'" % coord_space)


func _perform_click_at(
	pos: Vector2,
	btn_idx: int,
	double_click: bool,
	modifiers: Variant,
	warp_mouse: bool
) -> void:
	if warp_mouse:
		Input.warp_mouse(pos)

	var motion := InputEventMouseMotion.new()
	motion.position = pos
	motion.global_position = pos
	_apply_modifiers(motion, modifiers)
	Input.parse_input_event(motion)
	await process_frame

	var press := InputEventMouseButton.new()
	press.button_index = btn_idx as MouseButton
	press.pressed = true
	press.double_click = double_click
	press.position = pos
	press.global_position = pos
	press.button_mask = _mouse_button_mask_for(btn_idx) as MouseButtonMask
	_apply_modifiers(press, modifiers)
	Input.parse_input_event(press)
	await process_frame

	# Always dispatch release after press so no button remains stuck.
	var release := InputEventMouseButton.new()
	release.button_index = btn_idx as MouseButton
	release.pressed = false
	release.double_click = false
	release.position = pos
	release.global_position = pos
	release.button_mask = 0 as MouseButtonMask
	_apply_modifiers(release, modifiers)
	Input.parse_input_event(release)
	await process_frame


func _handle_click(params: Dictionary) -> Dictionary:
	var btn_name: String = str(params.get("button", "left"))
	var btn_idx: int = _parse_mouse_button(btn_name)
	if btn_idx == -1:
		return _err(ERR_INVALID_PARAMS, "Invalid mouse button '%s'; expected left, right, or middle" % btn_name)

	var double_click: bool = bool(params.get("double_click", false))
	var modifiers: Variant = params.get("modifiers", [])
	var warp_mouse: bool = bool(params.get("warp_mouse", true))
	var force: bool = bool(params.get("force", false))

	var has_selector: bool = (
		(params.has("node_path") and params["node_path"] != null and not str(params["node_path"]).is_empty())
		or (params.has("text") and params["text"] != null)
	)

	var resolved_path: Variant = null
	var click_pos: Vector2 = Vector2.ZERO

	if has_selector:
		var sel: Dictionary = _resolve_control(params)
		if sel.has("error"):
			return sel
		var target: Control = sel["control"]
		resolved_path = str(target.get_path())

		if not force:
			if not _is_node_visible_respecting_layers(target):
				return _err(ERR_NOT_VISIBLE, "Target node is not visible: %s" % resolved_path)
			if _is_control_disabled(target):
				return _err(ERR_DISABLED, "Target node is disabled: %s" % resolved_path)
			await _ensure_scrolled_into_view(target)
			var srect: Rect2 = _control_screen_rect(target)
			if srect.size.x <= 0.0 or srect.size.y <= 0.0:
				return _err(ERR_ZERO_SIZE, "Target node has zero size: %s" % resolved_path)
			click_pos = srect.get_center()
			var occluder: Control = _find_occluder(target, click_pos)
			if occluder != null:
				var occ_path: String = str(occluder.get_path())
				return _err(
					ERR_OCCLUDED,
					"Target node %s is occluded at %s by %s" % [resolved_path, [click_pos.x, click_pos.y], occ_path],
					{"occluder_path": occ_path, "target_path": resolved_path}
				)
		else:
			await _ensure_scrolled_into_view(target)
			var srect_force: Rect2 = _control_screen_rect(target)
			click_pos = srect_force.get_center()
	elif params.has("x") and params.has("y") and params["x"] != null and params["y"] != null:
		var coord_space: String = str(params.get("coordinate_space", "screen"))
		var pt_res: Dictionary = _resolve_point(float(params["x"]), float(params["y"]), coord_space)
		if pt_res.has("error"):
			return pt_res
		click_pos = pt_res["pos"]
	else:
		return _err(ERR_INVALID_PARAMS, "click requires node_path, text, or x+y coordinates")

	await _perform_click_at(click_pos, btn_idx, double_click, modifiers, warp_mouse)

	return _ok({
		"resolved_node_path": resolved_path,
		"clicked_screen_pos": [snappedf(click_pos.x, 0.01), snappedf(click_pos.y, 0.01)],
		"focused_path": _get_focused_path(),
	})


func _handle_hover(params: Dictionary) -> Dictionary:
	var park: bool = bool(params.get("park", false))
	var dwell_ms: int = clampi(int(params.get("dwell_ms", 0)), 0, 5000)
	var settle_frames: int = maxi(0, int(params.get("settle_frames", 2)))
	var force: bool = bool(params.get("force", false))

	var has_selector: bool = (
		(params.has("node_path") and params["node_path"] != null and not str(params["node_path"]).is_empty())
		or (params.has("text") and params["text"] != null)
	)

	var resolved_path: Variant = null
	var hover_pos: Vector2 = Vector2.ZERO

	if park:
		hover_pos = Vector2.ZERO
		resolved_path = null
	elif has_selector:
		var sel: Dictionary = _resolve_control(params)
		if sel.has("error"):
			return sel
		var target: Control = sel["control"]
		resolved_path = str(target.get_path())

		if not force:
			if not _is_node_visible_respecting_layers(target):
				return _err(ERR_NOT_VISIBLE, "Target node is not visible: %s" % resolved_path)
			await _ensure_scrolled_into_view(target)
			var srect: Rect2 = _control_screen_rect(target)
			if srect.size.x <= 0.0 or srect.size.y <= 0.0:
				return _err(ERR_ZERO_SIZE, "Target node has zero size: %s" % resolved_path)
			hover_pos = srect.get_center()
		else:
			await _ensure_scrolled_into_view(target)
			var srect_force: Rect2 = _control_screen_rect(target)
			hover_pos = srect_force.get_center()
	elif params.has("x") and params.has("y") and params["x"] != null and params["y"] != null:
		var coord_space: String = str(params.get("coordinate_space", "screen"))
		var pt_res: Dictionary = _resolve_point(float(params["x"]), float(params["y"]), coord_space)
		if pt_res.has("error"):
			return pt_res
		hover_pos = pt_res["pos"]
	else:
		return _err(ERR_INVALID_PARAMS, "hover requires node_path, text, x+y coordinates, or park=true")

	Input.warp_mouse(hover_pos)
	var motion := InputEventMouseMotion.new()
	motion.position = hover_pos
	motion.global_position = hover_pos
	Input.parse_input_event(motion)

	for _i in range(settle_frames):
		await process_frame

	if dwell_ms > 0:
		var start_ms: int = Time.get_ticks_msec()
		while Time.get_ticks_msec() - start_ms < dwell_ms:
			await process_frame

	return _ok({
		"resolved_node_path": resolved_path,
		"hovered_screen_pos": [snappedf(hover_pos.x, 0.01), snappedf(hover_pos.y, 0.01)],
		"parked": park,
	})


func _send_key_press(keycode: int, unicode: int, modifiers: Variant) -> void:
	var down := InputEventKey.new()
	down.keycode = keycode as Key
	down.physical_keycode = keycode as Key
	down.unicode = unicode
	down.pressed = true
	_apply_modifiers(down, modifiers)
	Input.parse_input_event(down)
	await process_frame

	# Always dispatch key release even after single-frame delivery.
	var up := InputEventKey.new()
	up.keycode = keycode as Key
	up.physical_keycode = keycode as Key
	up.unicode = 0
	up.pressed = false
	_apply_modifiers(up, modifiers)
	Input.parse_input_event(up)
	await process_frame


func _resolve_keycode(key_name: String) -> int:
	var trimmed: String = key_name.strip_edges()
	var upper: String = trimmed.to_upper()
	match upper:
		"ESC", "ESCAPE":
			return KEY_ESCAPE
		"RETURN", "ENTER":
			return KEY_ENTER
		"TAB":
			return KEY_TAB
		"SPACE", "SPACEBAR":
			return KEY_SPACE
		"BACKSPACE":
			return KEY_BACKSPACE
		"DEL", "DELETE":
			return KEY_DELETE
		"ARROWUP", "UP":
			return KEY_UP
		"ARROWDOWN", "DOWN":
			return KEY_DOWN
		"ARROWLEFT", "LEFT":
			return KEY_LEFT
		"ARROWRIGHT", "RIGHT":
			return KEY_RIGHT
		"HOME":
			return KEY_HOME
		"END":
			return KEY_END
		"PAGEUP", "PGUP":
			return KEY_PAGEUP
		"PAGEDOWN", "PGDOWN":
			return KEY_PAGEDOWN

	if upper.begins_with("KEY") and trimmed.length() == 4:
		var letter: String = trimmed.substr(3, 1)
		var kc_letter: int = OS.find_keycode_from_string(letter)
		if kc_letter != KEY_NONE:
			return kc_letter

	return OS.find_keycode_from_string(trimmed)


func _keycode_for_char(ch: String, codepoint: int) -> Dictionary:
	var shift: bool = false
	var kc: int = KEY_NONE
	if codepoint >= 97 and codepoint <= 122:
		kc = KEY_A + (codepoint - 97)
	elif codepoint >= 65 and codepoint <= 90:
		kc = KEY_A + (codepoint - 65)
		shift = true
	elif codepoint >= 48 and codepoint <= 57:
		kc = KEY_0 + (codepoint - 48)
	elif ch == " ":
		kc = KEY_SPACE
	elif ch == "\n":
		kc = KEY_ENTER
	elif ch == "\t":
		kc = KEY_TAB
	else:
		var found: int = OS.find_keycode_from_string(ch)
		if found != KEY_NONE:
			kc = found
	return {"keycode": kc, "shift": shift}


func _handle_type(params: Dictionary) -> Dictionary:
	if not params.has("text") or params["text"] == null:
		return _err(ERR_INVALID_PARAMS, "text is required")
	var text: String = str(params["text"])
	var clear_first: bool = bool(params.get("clear_first", false))
	var submit: bool = bool(params.get("submit", false))
	var node_path: String = str(params.get("node_path", "")).strip_edges()

	if not node_path.is_empty():
		var click_res: Dictionary = await _handle_click({"node_path": node_path})
		if click_res.has("error"):
			return click_res

	if clear_first:
		var select_all_modifier: String = "meta" if OS.get_name() == "macOS" else "ctrl"
		await _send_key_press(KEY_A, 0, [select_all_modifier])
		await _send_key_press(KEY_BACKSPACE, 0, [])

	for i in range(text.length()):
		var ch: String = text.substr(i, 1)
		var cp: int = text.unicode_at(i)
		var info: Dictionary = _keycode_for_char(ch, cp)
		var mods: Array[String] = []
		if bool(info["shift"]):
			mods.append("shift")
		await _send_key_press(int(info["keycode"]), cp, mods)

	if submit:
		await _send_key_press(KEY_ENTER, 0, [])

	return _ok({
		"focused_path": _get_focused_path(),
		"chars_sent": text.length(),
	})


func _handle_key(params: Dictionary) -> Dictionary:
	var key_name: String = str(params.get("key", "")).strip_edges()
	if key_name.is_empty():
		return _err(ERR_INVALID_PARAMS, "key is required")

	var kc: int = _resolve_keycode(key_name)
	if kc == KEY_NONE:
		return _err(ERR_INVALID_PARAMS, "Unknown key name: '%s'" % key_name)

	var modifiers: Variant = params.get("modifiers", [])
	var repeat: int = maxi(1, int(params.get("repeat", 1)))

	var unicode: int = 0
	var has_ctrl_alt_meta: bool = false
	if modifiers is Array:
		for raw_mod in (modifiers as Array):
			var ml: String = str(raw_mod).to_lower()
			if ml == "ctrl" or ml == "control" or ml == "alt" or ml == "meta" or ml == "cmd" or ml == "super":
				has_ctrl_alt_meta = true
	if not has_ctrl_alt_meta:
		if kc == KEY_SPACE:
			unicode = 32
		elif key_name.length() == 1:
			unicode = key_name.unicode_at(0)

	for _r in range(repeat):
		await _send_key_press(kc, unicode, modifiers)

	return _ok({
		"focused_path": _get_focused_path(),
	})


func _handle_scroll(params: Dictionary) -> Dictionary:
	var dir: String = str(params.get("direction", "")).to_lower()
	var wheel_btn: int = -1
	match dir:
		"up":
			wheel_btn = MOUSE_BUTTON_WHEEL_UP
		"down":
			wheel_btn = MOUSE_BUTTON_WHEEL_DOWN
		"left":
			wheel_btn = MOUSE_BUTTON_WHEEL_LEFT
		"right":
			wheel_btn = MOUSE_BUTTON_WHEEL_RIGHT
		_:
			return _err(ERR_INVALID_PARAMS, "Invalid scroll direction '%s'; expected up, down, left, or right" % dir)

	var steps: int = maxi(1, int(params.get("steps", 3)))
	var pos: Vector2 = Vector2.ZERO

	if params.has("node_path") and params["node_path"] != null and not str(params["node_path"]).is_empty():
		var sel: Dictionary = _resolve_control({"node_path": params["node_path"]})
		if sel.has("error"):
			return sel
		var target: Control = sel["control"]
		pos = _control_screen_rect(target).get_center()
	elif params.has("x") and params.has("y") and params["x"] != null and params["y"] != null:
		var coord_space: String = str(params.get("coordinate_space", "screen"))
		var pt_res: Dictionary = _resolve_point(float(params["x"]), float(params["y"]), coord_space)
		if pt_res.has("error"):
			return pt_res
		pos = pt_res["pos"]
	else:
		return _err(ERR_INVALID_PARAMS, "scroll requires node_path or x+y coordinates")

	Input.warp_mouse(pos)
	var motion := InputEventMouseMotion.new()
	motion.position = pos
	motion.global_position = pos
	Input.parse_input_event(motion)
	await process_frame

	for _i in range(steps):
		var press := InputEventMouseButton.new()
		press.button_index = wheel_btn as MouseButton
		press.pressed = true
		press.factor = 1.0
		press.position = pos
		press.global_position = pos
		Input.parse_input_event(press)
		await process_frame

		var release := InputEventMouseButton.new()
		release.button_index = wheel_btn as MouseButton
		release.pressed = false
		release.factor = 1.0
		release.position = pos
		release.global_position = pos
		Input.parse_input_event(release)
		await process_frame

	return _ok({
		"screen_pos": [snappedf(pos.x, 0.01), snappedf(pos.y, 0.01)],
		"steps": steps,
	})


func _resolve_endpoint(ep: Variant, default_coord_space: String) -> Dictionary:
	if not (ep is Dictionary):
		return _err(ERR_INVALID_PARAMS, "drag endpoint must be an object with node_path or x+y")
	var d: Dictionary = ep
	if d.has("node_path") and d["node_path"] != null and not str(d["node_path"]).is_empty():
		var sel: Dictionary = _resolve_control({"node_path": d["node_path"]})
		if sel.has("error"):
			return sel
		var target: Control = sel["control"]
		return {"pos": _control_screen_rect(target).get_center()}
	if d.has("x") and d.has("y") and d["x"] != null and d["y"] != null:
		var cs: String = str(d.get("coordinate_space", default_coord_space))
		return _resolve_point(float(d["x"]), float(d["y"]), cs)
	return _err(ERR_INVALID_PARAMS, "drag endpoint requires node_path or x+y")


func _handle_drag(params: Dictionary) -> Dictionary:
	var btn_name: String = str(params.get("button", "left"))
	var btn_idx: int = _parse_mouse_button(btn_name)
	if btn_idx == -1:
		return _err(ERR_INVALID_PARAMS, "Invalid mouse button '%s'" % btn_name)

	var steps: int = maxi(1, int(params.get("steps", 8)))
	var default_cs: String = str(params.get("coordinate_space", "screen"))

	var from_res: Dictionary = _resolve_endpoint(params.get("from", null), default_cs)
	if from_res.has("error"):
		return from_res
	var to_res: Dictionary = _resolve_endpoint(params.get("to", null), default_cs)
	if to_res.has("error"):
		return to_res

	var from_pos: Vector2 = from_res["pos"]
	var to_pos: Vector2 = to_res["pos"]
	var mask: int = _mouse_button_mask_for(btn_idx)

	Input.warp_mouse(from_pos)
	var start_motion := InputEventMouseMotion.new()
	start_motion.position = from_pos
	start_motion.global_position = from_pos
	Input.parse_input_event(start_motion)
	await process_frame

	var press := InputEventMouseButton.new()
	press.button_index = btn_idx as MouseButton
	press.pressed = true
	press.position = from_pos
	press.global_position = from_pos
	press.button_mask = mask as MouseButtonMask
	Input.parse_input_event(press)
	await process_frame

	var prev_pos: Vector2 = from_pos
	for step in range(1, steps + 1):
		var t: float = float(step) / float(steps)
		var cur_pos: Vector2 = from_pos.lerp(to_pos, t)
		Input.warp_mouse(cur_pos)
		var step_motion := InputEventMouseMotion.new()
		step_motion.position = cur_pos
		step_motion.global_position = cur_pos
		step_motion.relative = cur_pos - prev_pos
		step_motion.button_mask = mask as MouseButtonMask
		Input.parse_input_event(step_motion)
		prev_pos = cur_pos
		await process_frame

	var release := InputEventMouseButton.new()
	release.button_index = btn_idx as MouseButton
	release.pressed = false
	release.position = to_pos
	release.global_position = to_pos
	release.button_mask = 0 as MouseButtonMask
	Input.parse_input_event(release)
	await process_frame

	return _ok({
		"from_screen_pos": [snappedf(from_pos.x, 0.01), snappedf(from_pos.y, 0.01)],
		"to_screen_pos": [snappedf(to_pos.x, 0.01), snappedf(to_pos.y, 0.01)],
	})


func _layout_snapshot(root_node: Node) -> Dictionary:
	var controls: Array[Control] = []
	_collect_visible_controls(root_node, controls)
	var snap: Dictionary = {}
	for c in controls:
		snap[str(c.get_path())] = _control_screen_rect(c)
	return snap


func _json_values_equal(actual: Variant, expected: Variant, tolerance: float) -> bool:
	if actual == null or expected == null:
		return actual == null and expected == null

	var actual_is_num: bool = (actual is int) or (actual is float)
	var expected_is_num: bool = (expected is int) or (expected is float)
	if actual_is_num or expected_is_num:
		if not (actual_is_num and expected_is_num):
			return false
		return absf(float(actual) - float(expected)) <= tolerance

	if actual is bool or expected is bool:
		return (actual is bool) and (expected is bool) and (bool(actual) == bool(expected))

	if actual is String or expected is String:
		return (actual is String) and (expected is String) and (str(actual) == str(expected))

	if actual is Array or expected is Array:
		if not (actual is Array and expected is Array):
			return false
		var a_arr: Array = actual
		var e_arr: Array = expected
		if a_arr.size() != e_arr.size():
			return false
		for i in range(a_arr.size()):
			if not _json_values_equal(a_arr[i], e_arr[i], tolerance):
				return false
		return true

	if actual is Dictionary or expected is Dictionary:
		if not (actual is Dictionary and expected is Dictionary):
			return false
		var a_dict: Dictionary = actual
		var e_dict: Dictionary = expected
		if a_dict.size() != e_dict.size():
			return false
		for k in e_dict.keys():
			if not a_dict.has(k):
				return false
			if not _json_values_equal(a_dict[k], e_dict[k], tolerance):
				return false
		return true

	return typeof(actual) == typeof(expected) and actual == expected


func _check_wait_condition(
	condition: String,
	node_path: String,
	expected_text: String,
	params: Dictionary
) -> Dictionary:
	match condition:
		"node_exists":
			if node_path.is_empty():
				return {"error": _err(ERR_INVALID_PARAMS, "node_path is required for condition 'node_exists'")}
			var n: Node = _find_node(node_path)
			return {"satisfied": n != null, "state": {"exists": n != null}}
		"node_visible":
			if node_path.is_empty():
				return {"error": _err(ERR_INVALID_PARAMS, "node_path is required for condition 'node_visible'")}
			var n: Node = _find_node(node_path)
			if n == null:
				return {"satisfied": false, "state": {"exists": false}}
			var vis: bool = _is_node_visible_respecting_layers(n)
			var non_zero: bool = true
			if n is Control:
				var r: Rect2 = _control_screen_rect(n as Control)
				non_zero = r.size.x > 0.0 and r.size.y > 0.0
			return {"satisfied": vis and non_zero, "state": {"exists": true, "visible": vis, "non_zero_size": non_zero}}
		"node_hidden":
			if node_path.is_empty():
				return {"error": _err(ERR_INVALID_PARAMS, "node_path is required for condition 'node_hidden'")}
			var n: Node = _find_node(node_path)
			if n == null:
				return {"satisfied": true, "state": {"exists": false}}
			var vis: bool = _is_node_visible_respecting_layers(n)
			return {"satisfied": not vis, "state": {"exists": true, "visible": vis}}
		"text_contains":
			if node_path.is_empty():
				return {"error": _err(ERR_INVALID_PARAMS, "node_path is required for condition 'text_contains'")}
			var n: Node = _find_node(node_path)
			if n == null:
				return {"satisfied": false, "state": {"exists": false}}
			var actual: String = _extract_control_text(n)
			return {"satisfied": actual.contains(expected_text), "state": {"exists": true, "text": actual}}
		"property_equals":
			if node_path.is_empty():
				return {"error": _err(ERR_INVALID_PARAMS, "node_path is required for condition 'property_equals'")}
			var prop_path: String = str(params.get("property", "")).strip_edges()
			if prop_path.is_empty():
				return {"error": _err(ERR_INVALID_PARAMS, "property is required for condition 'property_equals'")}
			var tolerance: float = float(params.get("tolerance", 0.0001))
			if tolerance < 0.0:
				return {"error": _err(ERR_INVALID_PARAMS, "tolerance must be >= 0")}
			var expected_val: Variant = params.get("value", null)
			var n: Node = _find_node(node_path)
			if n == null:
				return {"satisfied": false, "state": {"exists": false}}
			var prop_res: Dictionary = _get_dotted_property(n, prop_path)
			if prop_res.has("error"):
				var err_dict: Dictionary = prop_res["error"]
				return {
					"satisfied": false,
					"state": {
						"exists": true,
						"property": prop_path,
						"error": str(err_dict.get("message", "Property error")),
					},
				}
			var actual_json: Variant = _variant_to_json(prop_res["value"])
			var matched: bool = _json_values_equal(actual_json, expected_val, tolerance)
			return {
				"satisfied": matched,
				"state": {
					"exists": true,
					"property": prop_path,
					"value": actual_json,
				},
			}
		_:
			return {"error": _err(ERR_INVALID_PARAMS, "Unknown wait_until condition: '%s'" % condition)}


func _handle_wait_until(params: Dictionary) -> Dictionary:
	var condition: String = str(params.get("condition", "")).strip_edges()
	if condition.is_empty():
		return _err(ERR_INVALID_PARAMS, "condition is required")

	var node_path: String = str(params.get("node_path", "")).strip_edges()
	var expected_text: String = str(params.get("text", ""))
	var frames_param: int = int(params.get("frames", 1))
	var timeout_ms: int = maxi(1, int(params.get("timeout_ms", 5000)))
	var start_ms: int = Time.get_ticks_msec()
	var frames_waited: int = 0

	if condition == "frames":
		var target_frames: int = maxi(1, frames_param)
		for _i in range(target_frames):
			await process_frame
			frames_waited += 1
		return _ok({
			"satisfied": true,
			"elapsed_ms": Time.get_ticks_msec() - start_ms,
			"frames_waited": frames_waited,
		})

	if condition == "layout_stable":
		var scope_path: String = "/root" if node_path.is_empty() else node_path
		var scope_node: Node = _find_node(scope_path)
		if scope_node == null:
			return _err(ERR_NODE_NOT_FOUND, "node_path not found: %s" % scope_path)
		var required_stable: int = maxi(1, int(params.get("frames", 2)))
		var stable_count: int = 0
		var prev_snap: Dictionary = _layout_snapshot(scope_node)
		while true:
			await process_frame
			frames_waited += 1
			var cur_snap: Dictionary = _layout_snapshot(scope_node)
			if cur_snap == prev_snap:
				stable_count += 1
				if stable_count >= required_stable:
					return _ok({
						"satisfied": true,
						"elapsed_ms": Time.get_ticks_msec() - start_ms,
						"frames_waited": frames_waited,
					})
			else:
				stable_count = 0
			prev_snap = cur_snap
			var elapsed: int = Time.get_ticks_msec() - start_ms
			if elapsed >= timeout_ms:
				return _err(
					ERR_WAIT_TIMEOUT,
					"wait_until timed out waiting for layout_stable after %dms" % elapsed,
					{"condition": condition, "elapsed_ms": elapsed, "frames_waited": frames_waited, "stable_count": stable_count}
				)

	while true:
		var check: Dictionary = _check_wait_condition(condition, node_path, expected_text, params)
		if check.has("error"):
			return check["error"]
		if bool(check.get("satisfied", false)):
			return _ok({
				"satisfied": true,
				"elapsed_ms": Time.get_ticks_msec() - start_ms,
				"frames_waited": frames_waited,
			})
		var elapsed: int = Time.get_ticks_msec() - start_ms
		if elapsed >= timeout_ms:
			return _err(
				ERR_WAIT_TIMEOUT,
				"wait_until timed out for condition '%s' after %dms" % [condition, elapsed],
				{
					"condition": condition,
					"node_path": node_path,
					"elapsed_ms": elapsed,
					"frames_waited": frames_waited,
					"current_state": check.get("state", {}),
				}
			)
		await process_frame
		frames_waited += 1

	return _err(ERR_INTERNAL, "unreachable")


func _get_dotted_property(root_obj: Object, prop_path: String) -> Dictionary:
	var parts: PackedStringArray = prop_path.split(".", false)
	if parts.is_empty():
		return _err(ERR_INVALID_PARAMS, "property cannot be empty")

	var cur: Variant = root_obj
	for seg in parts:
		if cur is Object:
			var obj: Object = cur
			if not (seg in obj):
				return _err(ERR_PROPERTY_NOT_FOUND, "Property segment '%s' not found on %s" % [seg, obj.get_class()])
			cur = obj.get(seg)
		elif cur is Dictionary:
			var d: Dictionary = cur
			if not d.has(seg):
				return _err(ERR_PROPERTY_NOT_FOUND, "Dictionary key '%s' not found" % seg)
			cur = d[seg]
		elif cur is Vector2:
			var v2: Vector2 = cur
			match seg:
				"x": cur = v2.x
				"y": cur = v2.y
				_: return _err(ERR_PROPERTY_NOT_FOUND, "Vector2 has no field '%s'" % seg)
		elif cur is Vector2i:
			var v2i: Vector2i = cur
			match seg:
				"x": cur = v2i.x
				"y": cur = v2i.y
				_: return _err(ERR_PROPERTY_NOT_FOUND, "Vector2i has no field '%s'" % seg)
		elif cur is Vector3:
			var v3: Vector3 = cur
			match seg:
				"x": cur = v3.x
				"y": cur = v3.y
				"z": cur = v3.z
				_: return _err(ERR_PROPERTY_NOT_FOUND, "Vector3 has no field '%s'" % seg)
		elif cur is Color:
			var col: Color = cur
			match seg:
				"r": cur = col.r
				"g": cur = col.g
				"b": cur = col.b
				"a": cur = col.a
				"r8": cur = col.r8
				"g8": cur = col.g8
				"b8": cur = col.b8
				"a8": cur = col.a8
				_: return _err(ERR_PROPERTY_NOT_FOUND, "Color has no field '%s'" % seg)
		elif cur is Rect2:
			var rc: Rect2 = cur
			match seg:
				"position": cur = rc.position
				"size": cur = rc.size
				"end": cur = rc.end
				_: return _err(ERR_PROPERTY_NOT_FOUND, "Rect2 has no field '%s'" % seg)
		else:
			return _err(ERR_PROPERTY_NOT_FOUND, "Cannot access property '%s' on value of type %s" % [seg, type_string(typeof(cur))])

	return {"value": cur}


func _handle_get_property(params: Dictionary) -> Dictionary:
	var node_path: String = str(params.get("node_path", "")).strip_edges()
	var property: String = str(params.get("property", "")).strip_edges()
	if node_path.is_empty() or property.is_empty():
		return _err(ERR_INVALID_PARAMS, "node_path and property are required")

	var node: Node = _find_node(node_path)
	if node == null:
		return _err(ERR_NODE_NOT_FOUND, "Node not found: %s" % node_path)

	var prop_res: Dictionary = _get_dotted_property(node, property)
	if prop_res.has("error"):
		return prop_res

	return _ok({
		"node_path": str(node.get_path()),
		"property": property,
		"value": _variant_to_json(prop_res["value"]),
	})


func _handle_call(params: Dictionary) -> Dictionary:
	var node_path: String = str(params.get("node_path", "")).strip_edges()
	var method_name: String = str(params.get("method", "")).strip_edges()
	if node_path.is_empty() or method_name.is_empty():
		return _err(ERR_INVALID_PARAMS, "node_path and method are required")

	var node: Node = _find_node(node_path)
	if node == null:
		return _err(ERR_NODE_NOT_FOUND, "Node not found: %s" % node_path)

	if not node.has_method(method_name):
		return _err(ERR_METHOD_MISSING, "Node %s has no method '%s'" % [node.get_path(), method_name])

	var args: Array = []
	if params.has("args") and params["args"] is Array:
		args = params["args"]

	var call_result: Variant = node.callv(method_name, args)
	await process_frame

	return _ok({
		"node_path": str(node.get_path()),
		"method": method_name,
		"result": _variant_to_json(call_result),
	})


func _handle_reload_scene(params: Dictionary) -> Dictionary:
	var target_scene: String = str(params.get("scene", "")).strip_edges()
	if target_scene.is_empty():
		target_scene = _current_scene_path

	if is_instance_valid(current_scene):
		var old_scene: Node = current_scene
		current_scene = null
		if old_scene.get_parent() == root:
			root.remove_child(old_scene)
		old_scene.queue_free()
		await process_frame

	var load_err: String = _load_scene_sync(target_scene)
	if not load_err.is_empty():
		return _err(ERR_INTERNAL, load_err)

	await process_frame

	return _ok({
		"scene": _current_scene_path,
		"viewport_size": _get_viewport_size(),
		"window_size": _get_window_size(),
	})


func _handle_resize(params: Dictionary) -> Dictionary:
	var raw_w: Variant = params.get("width", null)
	var raw_h: Variant = params.get("height", null)
	if not (raw_w is int or raw_w is float) or not (raw_h is int or raw_h is float):
		return _err(ERR_INVALID_PARAMS, "width and height must be integers")

	var w_num: float = float(raw_w)
	var h_num: float = float(raw_h)
	if not is_finite(w_num) or not is_finite(h_num) or w_num != floor(w_num) or h_num != floor(h_num):
		return _err(ERR_INVALID_PARAMS, "width and height must be integers")

	var w: int = int(w_num)
	var h: int = int(h_num)
	if w < 64 or w > 7680 or h < 64 or h > 4320:
		return _err(ERR_INVALID_PARAMS, "width must be in 64..=7680 and height in 64..=4320")

	var settle_frames: int = maxi(0, int(params.get("settle_frames", 2)))
	var target := Vector2i(w, h)
	DisplayServer.window_set_size(target)
	root.size = target

	for _i in range(settle_frames):
		await process_frame
	await RenderingServer.frame_post_draw

	return _ok({
		"requested_size": [w, h],
		"window_size": _get_window_size(),
		"viewport_size": _get_viewport_size(),
	})


func _handle_get_metrics(params: Dictionary) -> Dictionary:
	var raw_frames: Variant = params.get("frames", 30)
	if raw_frames == null:
		raw_frames = 30
	if not (raw_frames is int or raw_frames is float):
		return _err(ERR_INVALID_PARAMS, "frames must be an integer in 1..=300")

	var frames_num: float = float(raw_frames)
	if not is_finite(frames_num) or frames_num != floor(frames_num):
		return _err(ERR_INVALID_PARAMS, "frames must be an integer in 1..=300")

	var frames: int = int(frames_num)
	if frames < 1 or frames > 300:
		return _err(ERR_INVALID_PARAMS, "frames must be in 1..=300")

	await process_frame
	var start_us: int = Time.get_ticks_usec()
	var prev_us: int = start_us

	var frame_times: Array[float] = []
	var fps_samples: Array[float] = []
	var process_sum: float = 0.0
	var physics_sum: float = 0.0
	var draw_calls_sum: float = 0.0
	var primitives_sum: float = 0.0
	var objects_sum: float = 0.0
	var video_mem_bytes: int = 0
	var static_mem_bytes: int = 0

	for _i in range(frames):
		await process_frame
		var now_us: int = Time.get_ticks_usec()
		var dt_us: int = maxi(1, now_us - prev_us)
		var dt_ms: float = float(dt_us) / 1000.0
		prev_us = now_us
		frame_times.append(dt_ms)

		var mon_fps: float = Performance.get_monitor(Performance.TIME_FPS)
		var sample_fps: float = mon_fps if mon_fps > 0.0 else (1000.0 / dt_ms)
		fps_samples.append(sample_fps)

		process_sum += Performance.get_monitor(Performance.TIME_PROCESS) * 1000.0
		physics_sum += Performance.get_monitor(Performance.TIME_PHYSICS_PROCESS) * 1000.0
		draw_calls_sum += Performance.get_monitor(Performance.RENDER_TOTAL_DRAW_CALLS_IN_FRAME)
		primitives_sum += Performance.get_monitor(Performance.RENDER_TOTAL_PRIMITIVES_IN_FRAME)
		objects_sum += Performance.get_monitor(Performance.RENDER_TOTAL_OBJECTS_IN_FRAME)
		video_mem_bytes = int(Performance.get_monitor(Performance.RENDER_VIDEO_MEM_USED))
		static_mem_bytes = int(Performance.get_monitor(Performance.MEMORY_STATIC))

	var elapsed_ms: float = snappedf(float(maxi(1, prev_us - start_us)) / 1000.0, 0.01)

	frame_times.sort()
	var n: int = frame_times.size()
	var ft_sum: float = 0.0
	for ft in frame_times:
		ft_sum += ft
	var ft_avg: float = ft_sum / float(n)
	var idx_p50: int = int(floor(float(n - 1) * 0.50))
	var idx_p95: int = int(floor(float(n - 1) * 0.95))
	var ft_p50: float = frame_times[idx_p50]
	var ft_p95: float = frame_times[idx_p95]
	var ft_max: float = frame_times[n - 1]

	var fps_sum: float = 0.0
	var fps_min: float = fps_samples[0]
	var fps_max: float = fps_samples[0]
	for f in fps_samples:
		fps_sum += f
		if f < fps_min:
			fps_min = f
		if f > fps_max:
			fps_max = f
	var fps_avg: float = fps_sum / float(n)

	return _ok({
		"frames_sampled": frames,
		"elapsed_ms": elapsed_ms,
		"fps": {
			"avg": snappedf(fps_avg, 0.01),
			"min": snappedf(fps_min, 0.01),
			"max": snappedf(fps_max, 0.01),
		},
		"frame_time_ms": {
			"avg": snappedf(ft_avg, 0.01),
			"p50": snappedf(ft_p50, 0.01),
			"p95": snappedf(ft_p95, 0.01),
			"max": snappedf(ft_max, 0.01),
		},
		"process_ms_avg": snappedf(process_sum / float(n), 0.01),
		"physics_ms_avg": snappedf(physics_sum / float(n), 0.01),
		"draw_calls_avg": snappedf(draw_calls_sum / float(n), 0.01),
		"primitives_avg": snappedf(primitives_sum / float(n), 0.01),
		"objects_avg": snappedf(objects_sum / float(n), 0.01),
		"video_mem_bytes": video_mem_bytes,
		"static_mem_bytes": static_mem_bytes,
	})


func _handle_record_frames(params: Dictionary) -> Dictionary:
	var raw_path: String = str(params.get("raw_path", "")).strip_edges()
	if raw_path.is_empty():
		return _err(ERR_INVALID_PARAMS, "raw_path is required")

	var raw_frame_count: Variant = params.get("frame_count", null)
	if raw_frame_count == null or not (raw_frame_count is int or raw_frame_count is float):
		return _err(ERR_INVALID_PARAMS, "frame_count must be an integer in 2..=600")
	var fc_num: float = float(raw_frame_count)
	if not is_finite(fc_num) or fc_num != floor(fc_num):
		return _err(ERR_INVALID_PARAMS, "frame_count must be an integer in 2..=600")
	var frame_count: int = int(fc_num)
	if frame_count < 2 or frame_count > 600:
		return _err(ERR_INVALID_PARAMS, "frame_count must be in 2..=600")

	var raw_fps: Variant = params.get("target_fps", 24)
	if raw_fps == null:
		raw_fps = 24
	if not (raw_fps is int or raw_fps is float):
		return _err(ERR_INVALID_PARAMS, "target_fps must be an integer in 1..=60")
	var fps_num: float = float(raw_fps)
	if not is_finite(fps_num) or fps_num != floor(fps_num):
		return _err(ERR_INVALID_PARAMS, "target_fps must be an integer in 1..=60")
	var target_fps: int = int(fps_num)
	if target_fps < 1 or target_fps > 60:
		return _err(ERR_INVALID_PARAMS, "target_fps must be in 1..=60")

	var base_dir: String = raw_path.get_base_dir()
	if not base_dir.is_empty():
		DirAccess.make_dir_recursive_absolute(base_dir)
	var file: FileAccess = FileAccess.open(raw_path, FileAccess.WRITE)
	if file == null:
		var open_err: Error = FileAccess.get_open_error()
		return _err(ERR_SAVE_FAILED, "Failed to open raw recording file '%s' (error %d)" % [raw_path, open_err])

	var min_interval_usec: int = int(round(1_000_000.0 / float(target_fps)))
	var start_us: int = Time.get_ticks_usec()
	var next_target_us: int = start_us
	var width: int = 0
	var height: int = 0
	var frames_captured: int = 0

	for i in range(frame_count):
		if i > 0:
			await process_frame
			while Time.get_ticks_usec() < next_target_us:
				await process_frame
		await RenderingServer.frame_post_draw

		var now_us: int = Time.get_ticks_usec()
		if i == 0:
			next_target_us = now_us + min_interval_usec
		else:
			next_target_us = maxi(next_target_us + min_interval_usec, now_us)

		var tex: ViewportTexture = root.get_texture()
		if tex == null:
			file.close()
			return _err(ERR_CAPTURE_FAILED, "root viewport texture is null")
		var img: Image = tex.get_image()
		if img == null or img.is_empty():
			file.close()
			return _err(ERR_CAPTURE_FAILED, "failed to read image from root viewport texture")

		if i == 0:
			width = img.get_width()
			height = img.get_height()
		elif img.get_width() != width or img.get_height() != height:
			img.resize(width, height)

		img.convert(Image.FORMAT_RGB8)
		file.store_buffer(img.get_data())
		var write_err: Error = file.get_error()
		if write_err != OK:
			file.close()
			return _err(ERR_SAVE_FAILED, "Failed writing frame %d to '%s' (error %d)" % [i, raw_path, write_err])
		frames_captured += 1

	file.close()
	var end_us: int = Time.get_ticks_usec()
	var elapsed_ms: float = snappedf(float(maxi(1, end_us - start_us)) / 1000.0, 0.01)
	var actual_fps: float = snappedf(float(frames_captured) / maxf(float(elapsed_ms) / 1000.0, 0.001), 0.01)

	return _ok({
		"raw_path": raw_path,
		"width": width,
		"height": height,
		"frames_captured": frames_captured,
		"actual_fps": actual_fps,
		"elapsed_ms": elapsed_ms,
	})


func _variant_to_json(v: Variant) -> Variant:
	match typeof(v):
		TYPE_NIL:
			return null
		TYPE_BOOL, TYPE_INT, TYPE_FLOAT, TYPE_STRING:
			return v
		TYPE_STRING_NAME, TYPE_NODE_PATH:
			return str(v)
		TYPE_VECTOR2:
			var v2: Vector2 = v
			return [v2.x, v2.y]
		TYPE_VECTOR2I:
			var v2i: Vector2i = v
			return [v2i.x, v2i.y]
		TYPE_VECTOR3:
			var v3: Vector3 = v
			return [v3.x, v3.y, v3.z]
		TYPE_VECTOR3I:
			var v3i: Vector3i = v
			return [v3i.x, v3i.y, v3i.z]
		TYPE_VECTOR4:
			var v4: Vector4 = v
			return [v4.x, v4.y, v4.z, v4.w]
		TYPE_VECTOR4I:
			var v4i: Vector4i = v
			return [v4i.x, v4i.y, v4i.z, v4i.w]
		TYPE_RECT2:
			var r2: Rect2 = v
			return [r2.position.x, r2.position.y, r2.size.x, r2.size.y]
		TYPE_RECT2I:
			var r2i: Rect2i = v
			return [r2i.position.x, r2i.position.y, r2i.size.x, r2i.size.y]
		TYPE_COLOR:
			var c: Color = v
			return [c.r, c.g, c.b, c.a]
		TYPE_ARRAY, TYPE_PACKED_BYTE_ARRAY, TYPE_PACKED_INT32_ARRAY, TYPE_PACKED_INT64_ARRAY, TYPE_PACKED_FLOAT32_ARRAY, TYPE_PACKED_FLOAT64_ARRAY, TYPE_PACKED_STRING_ARRAY, TYPE_PACKED_VECTOR2_ARRAY, TYPE_PACKED_VECTOR3_ARRAY, TYPE_PACKED_COLOR_ARRAY:
			var out_arr: Array = []
			for item in v:
				out_arr.append(_variant_to_json(item))
			return out_arr
		TYPE_DICTIONARY:
			var out_dict: Dictionary = {}
			var d: Dictionary = v
			for k in d.keys():
				out_dict[str(k)] = _variant_to_json(d[k])
			return out_dict
		TYPE_OBJECT:
			if v == null:
				return null
			return str(v)
		_:
			return str(v)
