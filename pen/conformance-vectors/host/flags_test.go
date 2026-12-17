package host

import "flag"

// updateHostVectors is this package's only flag. Vector tests rewrite their JSON files when it is set and compare
// them byte for byte when it is not.
var updateHostVectors = flag.Bool("update-host-vectors", false, "rewrite the pen/conformance-vectors/host JSON vectors from Go")
