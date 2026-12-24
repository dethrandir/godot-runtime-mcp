extends Control

var frames := 0
var start_ms := 0
var out_dir := ""
var shots: Array = []
var marks := {}
var info := {}

func _ready() -> void:
	set_anchors_preset(Control.PRESET_FULL_RECT)
	var left := ColorRect.new()
	left.color = Color(0.9, 0.1, 0.1)
	left.set_anchors_preset(Control.PRESET_FULL_RECT)
	left.anchor_right = 0.5
	add_child(left)
	var right := ColorRect.new()
	right.color = Color(0.1, 0.2, 0.9)
	right.set_anchors_preset(Control.PRESET_FULL_RECT)
	right.anchor_left = 0.5
	add_child(right)
	var label := Label.new()
	label.text = "spike"
	label.position = Vector2(20, 20)
	add_child(label)
	var args := OS.get_cmdline_user_args()
	out_dir = OS.get_environment("SPIKE_OUT")
	if args.size() > 0:
		out_dir = args[0]
	start_ms = Time.get_ticks_msec()
	info = {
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
	if el >= 4000 and not marks.has("f4"):
		marks["f4"] = frames
		_shot("mid")
	if el >= 6000:
		_finish()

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
	info["shots"] = shots
	DirAccess.make_dir_recursive_absolute(out_dir)
	var f := FileAccess.open(out_dir.path_join("godot.json"), FileAccess.WRITE)
	if f:
		f.store_string(JSON.stringify(info, "  "))
		f.close()
	print("[spike] done ", JSON.stringify(info))
	get_tree().quit()
