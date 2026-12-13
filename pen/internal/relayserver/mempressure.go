package relayserver

import (
	"os"
	"strconv"
	"strings"
)

// memoryTight reports whether this process should refuse new relay sockets.
// Tests replace it. The default reads cgroup v2 on Linux and is a no-op elsewhere.
var memoryTight = platformMemoryTight

// memoryHeadroomTight is true when even the reclaimable file cache would leave under
// 10% of the cgroup limit free. A missing or unlimited cgroup is not tight.
func memoryHeadroomTight(maxRaw, currentRaw, stat string) bool {
	maxRaw = strings.TrimSpace(maxRaw)
	if maxRaw == "" || maxRaw == "max" {
		return false
	}
	limit, err := strconv.ParseUint(maxRaw, 10, 64)
	if err != nil || limit == 0 {
		return false
	}
	current, err := strconv.ParseUint(strings.TrimSpace(currentRaw), 10, 64)
	if err != nil {
		return false
	}
	var reclaim uint64
	for _, line := range strings.Split(stat, "\n") {
		key, val, ok := strings.Cut(line, " ")
		if !ok || (key != "inactive_file" && key != "active_file") {
			continue
		}
		n, err := strconv.ParseUint(val, 10, 64)
		if err != nil {
			continue
		}
		reclaim += n
	}
	used := current
	if reclaim < used {
		used -= reclaim
	} else {
		used = 0
	}
	if used > limit {
		return true
	}
	avail := limit - used
	return avail*10 < limit
}

func readCgroupFile(path string) string {
	b, err := os.ReadFile(path)
	if err != nil {
		return ""
	}
	return string(b)
}

func noiseSessionKind(b byte) bool {
	return b == 0x01 || b == 0x03 || b == 0x04
}
