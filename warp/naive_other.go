//go:build !windows

package main

import (
	"os/exec"
	"syscall"
)

// The child is killed when this helper's thread that started it exits (Linux
// and Android); the helper never ends that thread on its own.
func prepareChild(cmd *exec.Cmd) {
	cmd.SysProcAttr = childAttr()
}

func adoptChild(*exec.Cmd) {}

var _ = syscall.SIGKILL
