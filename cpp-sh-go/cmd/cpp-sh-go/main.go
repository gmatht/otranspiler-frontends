// cpp-sh-go CLI: C++14 source -> A1 shIR JSON (thin wrapper around the
// cppshgo library — the C++-only surface over the shared clib lowering).
package main

import (
	"fmt"
	"os"
	"strings"

	cppshgo "github.com/gmatht/sh2loop/frontends/cpp-sh-go"
)

func main() {
	args := os.Args[1:]
	var file string
	parseOnly := false
	emitCpp := false
	filcScan := false
	scan3rdparty := false
	scanTolerant := false
	preprocess := false
	compiler := ""
	var cppFlags []string
	var positionals []string
	for i := 0; i < len(args); i++ {
		a := args[i]
		switch {
		case a == "--parse":
			parseOnly = true
			continue
		case a == "--emit-cpp" || a == "--emit":
			emitCpp = true
			continue
		case a == "--filc-scan":
			filcScan = true
			continue
		case a == "--scan-3rdparty":
			scan3rdparty = true
			continue
		case a == "--scan-tolerant":
			scanTolerant = true
			continue
		case a == "--preprocess":
			preprocess = true
			continue
		case a == "--compiler" && i+1 < len(args):
			compiler = args[i+1]
			i++
			continue
		case strings.HasPrefix(a, "--cpp-flag="):
			cppFlags = append(cppFlags, strings.TrimPrefix(a, "--cpp-flag="))
			continue
		case a == "--shir" || a == "--raw" || a == "--lang":
			continue
		case a == "c" || a == "cpp" || a == "c++": // the --lang value
			continue
		}
		file = a
		positionals = append(positionals, a)
	}
	if filcScan {
		if len(positionals) == 0 {
			fmt.Fprintln(os.Stderr, "usage: cpp-sh-go --filc-scan [--preprocess [--compiler CXX] [--cpp-flag=FLAG]...] [--scan-3rdparty] [--scan-tolerant] <file-or-dir>...")
			os.Exit(2)
		}
		sites, errs := cppshgo.FilcScanPaths(positionals, preprocess, compiler, cppFlags, scan3rdparty, scanTolerant)
		if err := cppshgo.FilcWriteTSV(os.Stdout, sites); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(2)
		}
		for _, err := range errs {
			fmt.Fprintln(os.Stderr, "filc-scan:", err)
		}
		if len(errs) > 0 {
			os.Exit(1)
		}
		return
	}
	if file == "" {
		fmt.Fprintln(os.Stderr, "usage: cpp-sh-go --parse [--preprocess [--compiler CXX] [--cpp-flag=FLAG]...] <file.cc> | --emit-cpp [--preprocess [--compiler CXX] [--cpp-flag=FLAG]...] <file.cc> | --filc-scan [--preprocess [--compiler CXX] [--cpp-flag=FLAG]...] [--scan-3rdparty] <file-or-dir>... | --shir <file.cc> [--raw]")
		os.Exit(2)
	}
	src, err := os.ReadFile(file)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(2)
	}
	if emitCpp {
		var out string
		if preprocess {
			out, err = cppshgo.EmitCppPreprocessed(file, compiler, cppFlags)
		} else {
			out, err = cppshgo.EmitCpp(string(src))
		}
		if err != nil {
			fmt.Fprintln(os.Stderr, err.Error())
			os.Exit(1)
		}
		os.Stdout.WriteString(out)
		return
	}
	if parseOnly {
		if preprocess {
			err = cppshgo.ParsePreprocessed(file, compiler, cppFlags)
		} else {
			err = cppshgo.Parse(string(src))
		}
		if err != nil {
			fmt.Fprintln(os.Stderr, err.Error())
			os.Exit(1)
		}
		return
	}
	out, err := cppshgo.Shir(string(src))
	if err != nil {
		fmt.Fprintln(os.Stderr, err.Error())
		os.Exit(1)
	}
	os.Stdout.Write(out)
	os.Stdout.Write([]byte{'\n'})
}
