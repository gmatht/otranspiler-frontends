package clib

import (
	"encoding/json"
	"testing"
)

func countCallFunc(v any, fn string) int {
	n := 0
	switch x := v.(type) {
	case map[string]any:
		if x["type"] == "Call" && x["func"] == fn {
			n++
		}
		for _, child := range x {
			n += countCallFunc(child, fn)
		}
	case []any:
		for _, child := range x {
			n += countCallFunc(child, fn)
		}
	}
	return n
}

func findCalls(v any, fn string) []map[string]any {
	var out []map[string]any
	switch x := v.(type) {
	case map[string]any:
		if x["type"] == "Call" && x["func"] == fn {
			out = append(out, x)
		}
		for _, child := range x {
			out = append(out, findCalls(child, fn)...)
		}
	case []any:
		for _, child := range x {
			out = append(out, findCalls(child, fn)...)
		}
	}
	return out
}

func callStrArg(call map[string]any, i int) string {
	args, _ := call["args"].([]any)
	if i >= len(args) {
		return ""
	}
	m, _ := args[i].(map[string]any)
	if m["type"] == "Str" {
		v, _ := m["value"].(string)
		return v
	}
	return ""
}

func parseProgram(t *testing.T, src string) any {
	t.Helper()
	out, err := Shir(src)
	if err != nil {
		t.Fatalf("Shir failed: %v\nsource:\n%s", err, src)
	}
	var prog any
	if err := json.Unmarshal(out, &prog); err != nil {
		t.Fatalf("Shir emitted invalid JSON: %v\n%s", err, out)
	}
	return prog
}

func TestIntegerPointerRoundTripScalarCasts(t *testing.T) {
	cases := []struct {
		name string
		src  string
	}{
		{
			name: "long variable",
			src: `#include <stdio.h>
int main(void) { int x = 5; long a = (long)&x; int *p = (int *)a; *p = 9; printf("%d\n", x); return 0; }`,
		},
		{
			name: "direct pointer cast through long",
			src: `#include <stdio.h>
int main(void) { int x = 5; int *p = (int *)(long)&x; *p = 9; printf("%d\n", x); return 0; }`,
		},
		{
			name: "uintptr_t round trip",
			src: `#include <stdint.h>
#include <stdio.h>
int main(void) { int x = 5; uintptr_t a = (uintptr_t)&x; int *p = (int *)a; *p = 9; printf("%d\n", x); return 0; }`,
		},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			prog := parseProgram(t, tc.src)
			if got := countCallFunc(prog, "unsupported"); got != 0 {
				t.Fatalf("scalar round trip emitted %d unsupported call(s)", got)
			}
			if got := countCallFunc(prog, "setVar"); got < 2 {
				t.Fatalf("want stored x initialization and write (2 setVar calls), got %d", got)
			}
			if got := countCallFunc(prog, "getVar"); got < 1 {
				t.Fatalf("want printf read of x via getVar, got %d getVar call(s)", got)
			}
		})
	}
}

func TestIntegerPointerRoundTripHeapPointer(t *testing.T) {
	src := `#include <stdio.h>
#include <stdlib.h>
int main(void) {
    int *a = malloc(2 * sizeof(int));
    a[0] = 4;
    a[1] = 8;
    long addr = (long)a;
    int *b = (int *)addr;
    printf("%d %d\n", b[0], b[1]);
    free(a);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("heap round trip emitted %d unsupported call(s)", got)
	}
	for _, fn := range []string{"memAlloc", "memStore", "memLoad", "memFree"} {
		if got := countCallFunc(prog, fn); got < 1 {
			t.Fatalf("heap round trip missing %s runtime call", fn)
		}
	}
	if got := countCallFunc(prog, "memStore"); got < 2 {
		t.Fatalf("want both array element stores, got %d memStore call(s)", got)
	}
}

func TestIntegerPointerRoundTripMallocThroughInteger(t *testing.T) {
	src := `#include <stdio.h>
#include <stdlib.h>
int main(void) {
    long addr = (long)malloc(2 * sizeof(int));
    int *p = (int *)addr;
    p[0] = 4;
    p[1] = 8;
    printf("%d %d\n", p[0], p[1]);
    free(p);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("malloc integer round trip emitted %d unsupported call(s)", got)
	}
	for _, fn := range []string{"memAlloc", "memStore", "memLoad", "memFree"} {
		if got := countCallFunc(prog, fn); got < 1 {
			t.Fatalf("malloc integer round trip missing %s runtime call", fn)
		}
	}
}

func TestIntegerPointerRoundTripArrayPointer(t *testing.T) {
	src := `#include <stdio.h>
int main(void) {
    int a[3] = {1, 2, 3};
    long addr = (long)a;
    int *p = (int *)addr;
    printf("%d %d\n", p[1], p[2]);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("array round trip emitted %d unsupported call(s)", got)
	}
	if got := countCallFunc(prog, "arrayIndex"); got < 2 {
		t.Fatalf("want array element reads through the recovered pointer, got %d arrayIndex call(s)", got)
	}
}

func TestIntegerPointerByteOffsetHeap(t *testing.T) {
	src := `#include <stdio.h>
#include <stdlib.h>
int main(void) {
    int *a = malloc(2 * sizeof(int));
    a[0] = 4;
    a[1] = 8;
    long addr = (long)a + sizeof(int);
    int *p = (int *)addr;
    printf("%d\n", *p);
    free(a);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("heap byte offset emitted %d unsupported call(s)", got)
	}
	loads := findCalls(prog, "memLoad")
	if len(loads) == 0 {
		t.Fatal("heap byte offset missing memLoad")
	}
	if got := callStrArg(loads[0], 1); got != "1" {
		t.Fatalf("want byte offset 4 to become int element offset 1, got %q", got)
	}
}

func TestIntegerPointerByteOffsetArray(t *testing.T) {
	for _, tc := range []struct {
		name string
		off  string
	}{
		{"literal offset", "4"},
		{"sizeof offset", "sizeof(int)"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			src := `#include <stdio.h>
int main(void) {
    int a[3] = {1, 2, 3};
    long addr = (long)a + ` + tc.off + `;
    int *p = (int *)addr;
    printf("%d\n", *p);
    return 0;
}`
			prog := parseProgram(t, src)
			if got := countCallFunc(prog, "unsupported"); got != 0 {
				t.Fatalf("array byte offset emitted %d unsupported call(s)", got)
			}
			idxs := findCalls(prog, "arrayIndex")
			if len(idxs) == 0 {
				t.Fatal("array byte offset missing arrayIndex")
			}
			if got := callStrArg(idxs[0], 0); got != "a" {
				t.Fatalf("want arrayIndex base a, got %q", got)
			}
			if got := callStrArg(idxs[0], 1); got != "1" {
				t.Fatalf("want byte offset 4 to become array index 1, got %q", got)
			}
		})
	}
}

func TestIntegerPointerByteOffsetMalloc(t *testing.T) {
	src := `#include <stdio.h>
#include <stdlib.h>
int main(void) {
    long addr = (long)malloc(2 * sizeof(int)) + sizeof(int);
    int *p = (int *)addr;
    *p = 7;
    printf("%d\n", *p);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("malloc byte offset emitted %d unsupported call(s)", got)
	}
	if got := countCallFunc(prog, "memAlloc"); got < 1 {
		t.Fatal("malloc byte offset missing memAlloc")
	}
	stores := findCalls(prog, "memStore")
	if len(stores) == 0 {
		t.Fatal("malloc byte offset missing memStore")
	}
	if got := callStrArg(stores[0], 1); got != "1" {
		t.Fatalf("want byte offset 4 to become int element offset 1, got %q", got)
	}
	loads := findCalls(prog, "memLoad")
	if len(loads) == 0 || callStrArg(loads[0], 1) != "1" {
		t.Fatal("want memLoad at int element offset 1")
	}
}

func TestIntegerPointerByteOffsetDirectCast(t *testing.T) {
	src := `#include <stdio.h>
#include <stdlib.h>
int main(void) {
    int *a = malloc(2 * sizeof(int));
    a[0] = 4;
    a[1] = 8;
    int *p = (int *)((long)a + 4);
    printf("%d\n", *p);
    free(a);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("direct byte offset cast emitted %d unsupported call(s)", got)
	}
	loads := findCalls(prog, "memLoad")
	if len(loads) == 0 {
		t.Fatal("direct byte offset cast missing memLoad")
	}
	if got := callStrArg(loads[0], 1); got != "1" {
		t.Fatalf("want direct byte offset 4 to become int element offset 1, got %q", got)
	}
}

func TestRuntimeNamedHandleComplexLvalues(t *testing.T) {
	t.Run("array element callsite", func(t *testing.T) {
		src := `#include <stdio.h>
void set(int *p) { *p = 9; }
int main(void) { int a[3] = {1,2,3}; set(&a[1]); printf("%d\n", a[1]); return 0; }`
		prog := parseProgram(t, src)
		calls := findCalls(prog, "addrOf")
		if len(calls) == 0 {
			t.Fatal("missing addrOf for &a[1]")
		}
		args, _ := calls[0]["args"].([]any)
		if len(args) != 2 || callStrArg(calls[0], 0) != "a" || callStrArg(calls[0], 1) != "1" {
			t.Fatalf("want addrOf(\"a\", \"1\"), got args %#v", args)
		}
		if len(findCalls(prog, "memStore")) == 0 {
			t.Fatal("missing memStore in pointer callee")
		}
	})
	t.Run("struct field lvalue", func(t *testing.T) {
		src := `#include <stdio.h>
struct P { int x; int y; };
int main(void) { struct P p; p.x = 1; p.y = 2; int *q = &p.y; *q = 9; printf("%d %d\n", p.x, p.y); return 0; }`
		prog := parseProgram(t, src)
		var field string
		for _, c := range findCalls(prog, "addrOf") {
			if callStrArg(c, 0) == "p.y" {
				field = "p.y"
			}
		}
		if field == "" {
			t.Fatal("missing addrOf for struct field p.y")
		}
		stores := findCalls(prog, "memStore")
		if len(stores) == 0 {
			t.Fatal("missing memStore through struct-field pointer")
		}
	})
	t.Run("dynamic array index", func(t *testing.T) {
		src := `#include <stdio.h>
int main(void) { int a[3] = {1,2,3}; int i = 2; int *p = &a[i]; *p = 8; printf("%d\n", a[2]); return 0; }`
		prog := parseProgram(t, src)
		for _, c := range findCalls(prog, "addrOf") {
			args, _ := c["args"].([]any)
			if len(args) == 2 && callStrArg(c, 0) == "a" {
				idx, _ := args[1].(map[string]any)
				if idx["func"] == "getVar" && callStrArg(idx, 0) == "i" {
					return
				}
			}
		}
		t.Fatal("missing addrOf(\"a\", getVar(\"i\"))")
	})
}

func TestRuntimeNamedHandleBranchRetarget(t *testing.T) {
	src := `#include <stdio.h>
int main(void) { int a = 1, b = 2; int *p = &a; if (a > b) p = &b; *p = 7; printf("%d %d\n", a, b); return 0; }`
	prog := parseProgram(t, src)
	foundHvInit := false
	for _, c := range findCalls(prog, "setVar") {
		if callStrArg(c, 0) == "___hp_p" {
			foundHvInit = true
		}
	}
	if !foundHvInit {
		t.Fatal("branch-retargeted pointer missing runtime handle variable ___hp_p")
	}
	stores := findCalls(prog, "memStore")
	if len(stores) == 0 {
		t.Fatal("missing memStore through branch-retargeted pointer")
	}
	args, _ := stores[0]["args"].([]any)
	if len(args) == 0 {
		t.Fatal("memStore has no handle arg")
	}
	h, _ := args[0].(map[string]any)
	if h["func"] != "getVar" || callStrArg(h, 0) != "___hp_p" {
		t.Fatalf("want memStore handle getVar(___hp_p), got %#v", args[0])
	}
}

func TestRuntimeNamedHandlePointerArithmetic(t *testing.T) {
	src := `#include <stdio.h>
int main(void) { int a[3] = {1,2,3}; int *p = a; int s = 0; for (int i = 0; i < 3; i++) { s += *p; p++; } printf("%d\n", s); return 0; }`
	prog := parseProgram(t, src)
	foundAddr := false
	for _, c := range findCalls(prog, "addrOf") {
		if callStrArg(c, 0) == "a" {
			foundAddr = true
		}
	}
	if !foundAddr {
		t.Fatal("array decay pointer missing addrOf(\"a\")")
	}
	loads := findCalls(prog, "memLoad")
	if len(loads) == 0 {
		t.Fatal("named pointer arithmetic missing memLoad")
	}
	args, _ := loads[0]["args"].([]any)
	h, _ := args[0].(map[string]any)
	if h["func"] != "getVar" || callStrArg(h, 0) != "___hp_p" {
		t.Fatalf("want memLoad handle getVar(___hp_p), got %#v", args[0])
	}
	if len(findCalls(prog, "memAdvance")) == 0 {
		t.Fatal("named pointer arithmetic missing memAdvance")
	}
}

func TestIntegerPointerByteOffsetUpdate(t *testing.T) {
	src := `#include <stdio.h>
#include <stdlib.h>
int main(void) {
    int *a = malloc(3 * sizeof(int));
    a[0] = 1;
    a[1] = 2;
    a[2] = 3;
    long addr = (long)a;
    addr += sizeof(int);
    int *p = (int *)addr;
    printf("%d\n", *p);
    free(a);
    return 0;
}`
	prog := parseProgram(t, src)
	if got := countCallFunc(prog, "unsupported"); got != 0 {
		t.Fatalf("byte offset update emitted %d unsupported call(s)", got)
	}
	loads := findCalls(prog, "memLoad")
	if len(loads) == 0 {
		t.Fatal("byte offset update missing memLoad")
	}
	if got := callStrArg(loads[0], 1); got != "1" {
		t.Fatalf("want addr += sizeof(int) to reach int element offset 1, got %q", got)
	}
}
