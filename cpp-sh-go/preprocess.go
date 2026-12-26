package cppshgo

import (
	"bytes"
	"fmt"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
)

// ParsePreprocessed expands macros with the C++ compiler's preprocessor
// (compiler -E) using the supplied compile flags, keeps only the
// preprocessed lines that come from path, and parses them with Parse.
// C++ cannot be parsed correctly without macro expansion: Qt/KDE
// statement macros (Q_UNUSED, Q_GLOBAL_STATIC, Q_OBJECT) have no
// trailing semicolon, so raw tree-sitter reports missing ';'.
func ParsePreprocessed(path, compiler string, flags []string) error {
	src, err := preprocessMainFile(path, compiler, flags)
	if err != nil {
		return err
	}
	return Parse(src)
}

// EmitCppPreprocessed expands macros with the compiler's preprocessor, keeps
// the lines from path, and runs the C++ emitter/transformer on them.
func EmitCppPreprocessed(path, compiler string, flags []string) (string, error) {
	src, err := preprocessMainFile(path, compiler, flags)
	if err != nil {
		return "", err
	}
	return EmitCpp(src)
}

func preprocessMainFile(path, compiler string, flags []string) (string, error) {
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	if compiler == "" {
		compiler = "c++"
	}
	args := append([]string{"-E", "-x", "c++"}, flags...)
	args = append(args, abs)
	cmd := exec.Command(compiler, args...)
	var out, errb bytes.Buffer
	cmd.Stdout = &out
	cmd.Stderr = &errb
	if err := cmd.Run(); err != nil {
		msg := strings.TrimSpace(errb.String())
		if len(msg) > 400 {
			msg = msg[:400]
		}
		return "", fmt.Errorf("preprocess failed (%v): %s", err, msg)
	}
	return filterMainFile(out.Bytes(), abs), nil
}

// filterMainFile keeps output lines whose preprocessor line marker names
// target. It drops line markers themselves, so the parsed text is plain
// C++ from the requested translation unit, with its macros expanded.
func filterMainFile(pp []byte, target string) string {
	target = filepath.Clean(target)
	var b strings.Builder
	keep := false
	for _, line := range strings.Split(string(pp), "\n") {
		if strings.HasPrefix(line, "# ") {
			if file, ok := markerFile(line); ok {
				keep = filepath.Clean(file) == target
				continue
			}
		}
		if keep {
			b.WriteString(line)
			b.WriteByte('\n')
		}
	}
	return b.String()
}

// markerFile returns the quoted filename from a GCC/Clang line marker:
//
//	# 53 "/path/to/file.cpp" 1 2
func markerFile(line string) (string, bool) {
	i := strings.IndexByte(line, '"')
	if i < 0 {
		return "", false
	}
	for j := i + 1; j < len(line); j++ {
		if line[j] == '\\' {
			j++
			continue
		}
		if line[j] == '"' {
			q := line[i : j+1]
			s, err := strconv.Unquote(q)
			if err != nil {
				s = q[1 : len(q)-1]
			}
			return s, true
		}
	}
	return "", false
}
