extends Control

@onready var status_label: Label = $MainLayout/StatusLabel
@onready var action_button: Button = %ActionButton
@onready var name_input: LineEdit = $MainLayout/NameInput
@onready var scroll_box: ScrollContainer = $MainLayout/ScrollBox
@onready var modal_overlay: ColorRect = $ModalOverlay
@onready var defect_panel: Control = $DefectPanel

var hover_count: int = 0


func _ready() -> void:
	action_button.pressed.connect(_on_action_pressed)
	action_button.mouse_entered.connect(func() -> void: hover_count += 1)
	name_input.text_submitted.connect(_on_name_submitted)


func _on_action_pressed() -> void:
	var test_state: Node = get_node("/root/TestState")
	var new_count: int = int(test_state.call("bump", 1))
	status_label.text = "Count: %d" % new_count


func _on_name_submitted(new_text: String) -> void:
	status_label.text = "Name: %s" % new_text


func show_modal(show_overlay: bool) -> void:
	modal_overlay.visible = show_overlay


func show_defects(show_panel: bool) -> void:
	defect_panel.visible = show_panel


func get_scroll_v() -> int:
	return scroll_box.scroll_vertical
