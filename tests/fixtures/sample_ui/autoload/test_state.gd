extends Node

var boot_count: int = 1
var counter: int = 0


func bump(delta: int = 1) -> int:
	counter += delta
	return counter
