package cppshgo

import (
	"strings"
	"testing"
)

func mustEmit(t *testing.T, src string) string {
	t.Helper()
	out, err := EmitCpp(src)
	if err != nil {
		t.Fatalf("EmitCpp failed: %v", err)
	}
	return out
}

func TestEmitCppPointerRoundTrip(t *testing.T) {
	src := `#include <cstdint>
int main() {
    int x = 5;
    int *p = &x;
    uintptr_t addr = (uintptr_t) p;
    int *q = (int *) addr;
    *q = 9;
    return 0;
}
`
	out := mustEmit(t, src)
	want := `    void * addr = p;
`
	if !strings.Contains(out, want) {
		t.Errorf("missing transformed declaration %q in:\n%s", want, out)
	}
	if strings.Contains(out, "uintptr_t addr") || strings.Contains(out, "(uintptr_t) p") {
		t.Errorf("integer round trip was not removed:\n%s", out)
	}
	if !strings.Contains(out, "int *q = (int *) addr;") {
		t.Errorf("pointer cast use changed unexpectedly:\n%s", out)
	}
}

func TestEmitCppStaticCastForms(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t addr = static_cast<uintptr_t>(p);
    int *q = reinterpret_cast<int *>(addr);
    *q = 1;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * addr = p;") {
		t.Errorf("expected pointer storage, got:\n%s", out)
	}
	if !strings.Contains(out, "reinterpret_cast<int *>(addr)") {
		t.Errorf("pointer cast use changed unexpectedly:\n%s", out)
	}
}

func TestEmitCppConstPointer(t *testing.T) {
	src := `void f(const int *p) {
    uintptr_t addr = (uintptr_t) p;
    const int *q = (const int *) addr;
    (void) q;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "const void * addr = p;") {
		t.Errorf("expected const void pointer storage, got:\n%s", out)
	}
}

func TestEmitCppConstPointerStaticCastRefused(t *testing.T) {
	src := `void f(const int *p) {
    uintptr_t addr = (uintptr_t) p;
    int *q = static_cast<int *>(addr);
    (void) q;
}
`
	out := mustEmit(t, src)
	if out != src {
		t.Errorf("static_cast from const pointer should stay unchanged, got:\n%s", out)
	}
}

func TestEmitCppRefusesIntegerArithmetic(t *testing.T) {
	src := `void f(char *real, int alignment) {
    quintptr faked = reinterpret_cast<quintptr>(real) + alignment;
    faked &= ~(alignment - 1);
    void **p = reinterpret_cast<void **>(faked);
    (void) p;
}
`
	out := mustEmit(t, src)
	if out != src {
		t.Errorf("arithmetic use must stay unchanged, got:\n%s", out)
	}
}

func TestEmitCppRefusesMixedUse(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t addr = (uintptr_t) p;
    addr += 8;
    int *q = (int *) addr;
    (void) q;
}
`
	out := mustEmit(t, src)
	if out != src {
		t.Errorf("mixed integer/pointer use must stay unchanged, got:\n%s", out)
	}
}

func TestEmitCppAssignmentForm(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t addr;
    addr = (uintptr_t) p;
    int *q = (int *) addr;
    (void) q;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * addr;") || !strings.Contains(out, "addr = p;") {
		t.Errorf("expected pointer assignment form, got:\n%s", out)
	}
}

func TestEmitCppRoundTripFullCpp(t *testing.T) {
	src := `#include <vector>
template <typename T>
class Box {
public:
    T value;
    T get() const { return value; }
};
int main() {
    Box<std::vector<int>> b;
    // comment with uintptr_t addr = (uintptr_t) p;
    const char *s = "uintptr_t x = (uintptr_t) y;";
    (void) s;
    return 0;
}
`
	out := mustEmit(t, src)
	if out != src {
		t.Errorf("emitter changed untouched full C++:\n%s", out)
	}
}

func TestEmitCppSyntaxErrorRefused(t *testing.T) {
	if _, err := EmitCpp("int main( {\n"); err == nil {
		t.Fatal("expected syntax error")
	}
}

func TestEmitCppTaggedPointerLocal(t *testing.T) {
	src := `#include <cstdint>
int f(int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) | uintptr_t(1u);
    if ((d & uintptr_t(1u)) == uintptr_t(1u)) {
        int *q = reinterpret_cast<int *>(d & ~uintptr_t(1u));
        return *q;
    }
    return 0;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "#include <stdfil.h>") {
		t.Errorf("missing stdfil include:\n%s", out)
	}
	if !strings.Contains(out, "void * d = zorptr(p, static_cast<unsigned long>(uintptr_t(1u)));") {
		t.Errorf("missing tagged init rewrite:\n%s", out)
	}
	if !strings.Contains(out, "reinterpret_cast<uintptr_t>(d)") {
		t.Errorf("missing tag read rewrite:\n%s", out)
	}
	if !strings.Contains(out, "reinterpret_cast<int *>(zandptr(d, static_cast<unsigned long>(~uintptr_t(1u))))") {
		t.Errorf("missing masked pointer rewrite:\n%s", out)
	}
	if strings.Contains(out, "uintptr_t d =") {
		t.Errorf("storage stayed integer-typed:\n%s", out)
	}
}

func TestEmitCppTaggedCompoundAndSelfAssign(t *testing.T) {
	src := `void g(int *p, bool flag) {
    uintptr_t d = uintptr_t(p);
    if (flag) d |= uintptr_t(2u);
    d &= ~uintptr_t(4u);
    d ^= uintptr_t(8u);
    d = d | uintptr_t(16u);
    int *q = (int *)(d & ~uintptr_t(3u));
    *q = 1;
}
`
	out := mustEmit(t, src)
	for _, want := range []string{
		"void * d = p;",
		"d = zorptr(d, static_cast<unsigned long>(uintptr_t(2u)));",
		"d = zandptr(d, static_cast<unsigned long>(~uintptr_t(4u)));",
		"d = zxorptr(d, static_cast<unsigned long>(uintptr_t(8u)));",
		"d = zorptr(d, static_cast<unsigned long>(uintptr_t(16u)));",
		"(int *)zandptr(d, static_cast<unsigned long>(~uintptr_t(3u)))",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %q in:\n%s", want, out)
		}
	}
}

func TestEmitCppTaggedConstPointerSource(t *testing.T) {
	src := `void h(const int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) | 1;
    const int *q = reinterpret_cast<const int *>(d & ~uintptr_t(1u));
    (void)q;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * d = zorptr(const_cast<void *>(static_cast<const void *>(p)), static_cast<unsigned long>(1));") {
		t.Errorf("expected const-wrapped source, got:\n%s", out)
	}
}

func TestEmitCppTaggedBoolCompareForms(t *testing.T) {
	src := `void k(int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) | 2;
    if (d) { }
    if (!d) { }
    if (d == nullptr) { }
    if (d != 0) { }
    if (d && p) { }
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * d = zorptr(p, static_cast<unsigned long>(2));") {
		t.Errorf("expected pointer storage, got:\n%s", out)
	}
	if !strings.Contains(out, "if (d) { }") || !strings.Contains(out, "if (d == nullptr) { }") {
		t.Errorf("bool/null pointer tests changed unexpectedly:\n%s", out)
	}
}

func TestEmitCppTaggedRefusals(t *testing.T) {
	cases := []struct {
		name string
		src  string
	}{
		{"arithmetic", `void f(char *real, int alignment) {
    quintptr d = reinterpret_cast<quintptr>(real) | 1;
    d += alignment;
    char *q = reinterpret_cast<char *>(d & ~quintptr(1u));
    (void)q;
}
`},
		{"return", `quintptr f(int *p) {
    quintptr d = reinterpret_cast<quintptr>(p) | 1;
    return d;
}
`},
		{"call", `void use(quintptr);
void f(int *p) {
    quintptr d = reinterpret_cast<quintptr>(p) | 1;
    use(d);
}
`},
		{"nonnull-compare", `void f(int *p) {
    quintptr d = reinterpret_cast<quintptr>(p) | 1;
    if (d == 1) { }
}
`},
		{"zero-sentinel", `void f() {
    quintptr d = 0;
    d |= 1;
    if (d & 1) { }
}
`},
		{"mask-holds-pointer", `void f(int *p, int *q) {
    quintptr d = reinterpret_cast<quintptr>(p) | 1;
    int *r = reinterpret_cast<int *>(d & reinterpret_cast<quintptr>(q));
    (void)r;
}
`},
		{"integer-copy", `void f(int *p) {
    quintptr d = reinterpret_cast<quintptr>(p) | 1;
    quintptr e = d;
    (void)e;
}
`},
		{"tagged-field", `struct S {
    quintptr d;
    S(int *p) : d(reinterpret_cast<quintptr>(p) | 1) {}
};
`},
	}
	for _, tc := range cases {
		out := mustEmit(t, tc.src)
		if out != tc.src {
			t.Errorf("%s: expected unchanged source, got:\n%s", tc.name, out)
		}
	}
}

func TestEmitCppTaggedCstyleAndStaticCast(t *testing.T) {
	src := `void f(int *p) {
    quintptr d = (quintptr)(p) | quintptr(1u);
    int *q = static_cast<int *>(d & ~quintptr(1u));
    *q = 1;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * d = zorptr(p, static_cast<unsigned long>(quintptr(1u)));") {
		t.Errorf("missing C-style tagged init rewrite:\n%s", out)
	}
	if !strings.Contains(out, "static_cast<int *>(zandptr(d, static_cast<unsigned long>(~quintptr(1u))))") {
		t.Errorf("missing static_cast masked pointer rewrite:\n%s", out)
	}
}

func TestEmitCppTaggedAddTagInit(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) + (uintptr_t(1u) << 4);
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(16u));
    *q = 1;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "#include <stdfil.h>") {
		t.Errorf("missing stdfil include:\n%s", out)
	}
	if !strings.Contains(out, "void * d = zmkptr(p, reinterpret_cast<unsigned long>(p) + static_cast<unsigned long>((uintptr_t(1u) << 4)));") {
		t.Errorf("missing zmkptr init rewrite:\n%s", out)
	}
	if !strings.Contains(out, "reinterpret_cast<int *>(zandptr(d, static_cast<unsigned long>(~uintptr_t(16u))))") {
		t.Errorf("missing masked pointer rewrite:\n%s", out)
	}
}

func TestEmitCppTaggedCompoundAddSub(t *testing.T) {
	src := `void g(int *p, bool flag) {
    quintptr d = quintptr(p);
    d += 1u << 4;
    d -= 1u << 4;
    int *q = reinterpret_cast<int *>(d & ~quintptr(3u));
    *q = 1;
}
`
	out := mustEmit(t, src)
	for _, want := range []string{
		"void * d = p;",
		"d = zmkptr(d, reinterpret_cast<unsigned long>(d) + static_cast<unsigned long>(1u << 4));",
		"d = zmkptr(d, reinterpret_cast<unsigned long>(d) - static_cast<unsigned long>(1u << 4));",
		"reinterpret_cast<int *>(zandptr(d, static_cast<unsigned long>(~quintptr(3u))))",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %q in:\n%s", want, out)
		}
	}
}

func TestEmitCppTaggedArithSelfAssign(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) | 1u;
    d = d + 2u;
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(3u));
    (void)q;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * d = zorptr(p, static_cast<unsigned long>(1u));") {
		t.Errorf("missing tagged init rewrite:\n%s", out)
	}
	if !strings.Contains(out, "d = zmkptr(d, reinterpret_cast<unsigned long>(d) + static_cast<unsigned long>(2u));") {
		t.Errorf("missing zmkptr self-assign rewrite:\n%s", out)
	}
}

func TestEmitCppTaggedArithConstPointerSource(t *testing.T) {
	src := `void h(const int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) - 4u;
    const int *q = reinterpret_cast<const int *>(d & ~uintptr_t(3u));
    (void)q;
}
`
	out := mustEmit(t, src)
	base := "const_cast<void *>(static_cast<const void *>(p))"
	want := "void * d = zmkptr(" + base + ", reinterpret_cast<unsigned long>(" + base + ") - static_cast<unsigned long>(4u));"
	if !strings.Contains(out, want) {
		t.Errorf("missing const-wrapped zmkptr rewrite %q in:\n%s", want, out)
	}
}

func TestEmitCppTaggedArithRefusals(t *testing.T) {
	cases := []struct {
		name string
		src  string
	}{
		{"non-constant-offset", `void f(int *p, int tag) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) + tag;
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(3u));
    (void)q;
}
`},
		{"non-constant-compound", `void f(int *p, int tag) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) | 1u;
    d -= tag;
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(3u));
    (void)q;
}
`},
		{"other-arithmetic", `void f(int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) | 1u;
    d *= 2u;
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(3u));
    (void)q;
}
`},
		{"offset-not-pointer-source", `void f(int *p, int *q) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) + reinterpret_cast<uintptr_t>(q);
    int *r = reinterpret_cast<int *>(d & ~uintptr_t(3u));
    (void)r;
}
`},
		{"offset-mentions-pointer", `void f(int *p, int *q) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) + (reinterpret_cast<uintptr_t>(q) & 3u);
    int *r = reinterpret_cast<int *>(d & ~uintptr_t(3u));
    (void)r;
}
`},
		{"plain-offset-no-tag", `void f(int *p) {
    uintptr_t addr = (uintptr_t) p;
    addr += 8;
    int *q = (int *) addr;
    (void) q;
}
`},
	}
	for _, tc := range cases {
		out := mustEmit(t, tc.src)
		if out != tc.src {
			t.Errorf("%s: expected unchanged source, got:\n%s", tc.name, out)
		}
	}
}

func TestEmitCppTaggedAddNoMask(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t addr = (uintptr_t) p + 8u;
    int *q = (int *) addr;
    (void) q;
}
`
	out := mustEmit(t, src)
	if !strings.Contains(out, "void * addr = zmkptr(p, reinterpret_cast<unsigned long>(p) + static_cast<unsigned long>(8u));") {
		t.Errorf("missing zmkptr add rewrite:\n%s", out)
	}
	if !strings.Contains(out, "int *q = (int *) addr;") {
		t.Errorf("pointer cast use changed unexpectedly:\n%s", out)
	}
}

func TestEmitCppTaggedArithPreambleOnce(t *testing.T) {
	src := `void f(int *p) {
    uintptr_t d = reinterpret_cast<uintptr_t>(p) + 8u;
    int *q = reinterpret_cast<int *>(d & ~uintptr_t(7u));
    (void)q;
}
`
	out := mustEmit(t, src)
	if n := strings.Count(out, "FILC_EMIT_PTR_HELPERS"); n != 2 {
		t.Errorf("expected one guarded preamble (guard name twice), got %d:\n%s", n, out)
	}
	if n := strings.Count(out, "static inline void *zmkptr("); n != 1 {
		t.Errorf("expected exactly one zmkptr fallback, got %d:\n%s", n, out)
	}
	if !strings.Contains(out, "#include <stdfil.h>") {
		t.Errorf("missing stdfil include:\n%s", out)
	}
}
