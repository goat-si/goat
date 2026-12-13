//go:build linux

package relayserver

func platformMemoryTight() bool {
	return memoryHeadroomTight(
		readCgroupFile("/sys/fs/cgroup/memory.max"),
		readCgroupFile("/sys/fs/cgroup/memory.current"),
		readCgroupFile("/sys/fs/cgroup/memory.stat"),
	)
}

