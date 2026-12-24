extends Control

var frames := 0
var start_ms := 0
var out_dir := ""
var shots: Array = []
var marks := {}
var info := {}
var button: Button
var presses := 0
var clicked := false
var line: LineEdit
var typed := false
var warped := false
var did_resize := false
var tip_checked := false

func _ready() -> void:
	var left := ColorRect.new()
	left.color = Color(0.9, 0.1, 0.1)
	left.position = Vector2(0, 0)
	left.size = Vector2(320, 480)
	add_child(left)
	var right := ColorRect.new()
	right.color = Color(0.1, 0.2, 0.9)
	right.position = Vector2(320, 0)
	right.size = Vector2(320, 480)
	add_child(right)
	var label := Label.new()
	label.text = "spike"
	label.position = Vector2(20, 20)
	add_child(label)
	button = Button.new()
	button.text = "click me"
	button.position = Vector2(100, 100)
	button.size = Vector2(200, 60)
	button.tooltip_text = "tip"
	button.pressed.connect(func(): presses += 1)
	add_child(button)
	line = LineEdit.new()
	line.position = Vector2(100, 250)
	line.size = Vector2(300, 40)
	add_child(line)
	var args := OS.get_cmdline_user_args()
	out_dir = OS.get_environment("SPIKE_OUT")
	if args.size() > 0:
		out_dir = args[0]
	start_ms = Time.get_ticks_msec()
	info = {
		"focused_at_start": DisplayServer.window_is_focused(),
		"display_server": DisplayServer.get_name(),
		"driver": RenderingServer.get_current_rendering_driver_name(),
		"method": RenderingServer.get_current_rendering_method(),
		"adapter": RenderingServer.get_video_adapter_name(),
		"version": Engine.get_version_info().get("string", ""),
		"scale": DisplayServer.screen_get_scale(),
	}
	print("[spike] ready ", JSON.stringify(info))

func _process(_d: float) -> void:
	frames += 1
	var el := Time.get_ticks_msec() - start_ms
	if el >= 2000 and not marks.has("f2"):
		marks["f2"] = frames
	if el >= 800 and not marks.has("hover"):
		marks["hover"] = 1
		var mv := InputEventMouseMotion.new()
		mv.position = button.global_position + button.size / 2.0
		mv.global_position = mv.position
		Input.parse_input_event(mv)
	if el >= 1500 and not clicked:
		clicked = true
		_click(button.global_position + button.size / 2.0)
	if el >= 1700 and not warped:
		warped = true
		Input.warp_mouse(Vector2(50, 50))
	if el >= 2000 and not typed:
		typed = true
		line.grab_focus()
		for ch in "hi":
			for pr in [true, false]:
				var k := InputEventKey.new()
				k.keycode = OS.find_keycode_from_string(ch.to_upper())
				k.unicode = ch.unicode_at(0)
				k.pressed = pr
				Input.parse_input_event(k)
	if el >= 2400 and not did_resize:
		did_resize = true
		DisplayServer.window_set_size(Vector2i(800, 600))
	if el >= 3500 and not tip_checked:
		tip_checked = true
		var n := 0
		for c in get_tree().root.get_children():
			if c is Window and c.visible:
				n += 1
		info["tooltip_windows"] = n
		info["hovered"] = str(get_viewport().gui_get_hovered_control())
	if el >= 4000 and not marks.has("f4"):
		marks["f4"] = frames
		_shot("mid")
	if el >= 6000:
		_finish()

func _click(pos: Vector2) -> void:
	var mm := InputEventMouseMotion.new()
	mm.position = pos
	mm.global_position = pos
	Input.parse_input_event(mm)
	var down := InputEventMouseButton.new()
	down.position = pos
	down.global_position = pos
	down.button_index = MOUSE_BUTTON_LEFT
	down.pressed = true
	down.button_mask = MOUSE_BUTTON_MASK_LEFT
	Input.parse_input_event(down)
	var up := InputEventMouseButton.new()
	up.position = pos
	up.global_position = pos
	up.button_index = MOUSE_BUTTON_LEFT
	up.pressed = false
	Input.parse_input_event(up)

func _shot(tag: String) -> void:
	var img := get_viewport().get_texture().get_image()
	if img == null:
		shots.append({"tag": tag, "error": "null image"})
		return
	var colors := {}
	var w := img.get_width()
	var h := img.get_height()
	for yi in range(16):
		for xi in range(16):
			colors[img.get_pixel(int(xi * (w - 1) / 15.0), int(yi * (h - 1) / 15.0)).to_html()] = true
	DirAccess.make_dir_recursive_absolute(out_dir)
	img.save_png(out_dir.path_join("shot_%s.png" % tag))
	shots.append({"tag": tag, "w": w, "h": h, "distinct": colors.size(), "colors": colors.keys().slice(0, 6)})

func _finish() -> void:
	set_process(false)
	var el := Time.get_ticks_msec() - start_ms
	info["frames"] = frames
	info["elapsed_ms"] = el
	info["frames_first2s"] = marks.get("f2", -1)
	info["frames_2to4s"] = int(marks.get("f4", -1)) - int(marks.get("f2", 0))
	info["frames_last2s"] = frames - int(marks.get("f4", 0))
	info["win_pos"] = str(DisplayServer.window_get_position())
	info["win_size"] = str(DisplayServer.window_get_size())
	info["focused"] = DisplayServer.window_is_focused()
	info["button_presses"] = presses
	info["line_text"] = line.text
	info["vp_size"] = str(get_viewport().get_visible_rect().size)
	info["shots"] = shots
	DirAccess.make_dir_recursive_absolute(out_dir)
	var f := FileAccess.open(out_dir.path_join("godot.json"), FileAccess.WRITE)
	if f:
		f.store_string(JSON.stringify(info, "  "))
		f.close()
	print("[spike] done ", JSON.stringify(info))
	get_tree().quit()
