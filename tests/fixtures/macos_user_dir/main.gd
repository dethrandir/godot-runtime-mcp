extends Control


func _ready() -> void:
	var file: FileAccess = FileAccess.open("user://probe.txt", FileAccess.WRITE)
	if file != null:
		file.store_string("user directory probe")
		file.close()


func report_user_dir() -> String:
	return OS.get_user_data_dir()
