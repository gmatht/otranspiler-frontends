package cppshgo

import (
	"strings"
	"testing"
)

func filcKinds(sites []FilcSite) map[string][]FilcSite {
	out := map[string][]FilcSite{}
	for _, s := range sites {
		out[s.Kind] = append(out[s.Kind], s)
	}
	return out
}

func TestFilcScanLocalRoundTrip(t *testing.T) {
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
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	rt := byKind[filcKindLocalRoundTrip]
	if len(rt) != 1 {
		t.Fatalf("expected 1 local-roundtrip, got %d (%+v)", len(rt), sites)
	}
	if !strings.Contains(rt[0].Detail, "var=addr") || rt[0].Line != 5 {
		t.Errorf("unexpected roundtrip site: %+v", rt[0])
	}
	ptrsToInt := byKind[filcKindPtrToInt]
	if len(ptrsToInt) != 1 {
		t.Fatalf("expected 1 ptr-to-int, got %d (%+v)", len(ptrsToInt), sites)
	}
	if !strings.Contains(ptrsToInt[0].Detail, "context=local-init") ||
		!strings.Contains(ptrsToInt[0].Detail, "origin=pointer") ||
		!strings.Contains(ptrsToInt[0].Detail, "confidence=certain") {
		t.Errorf("unexpected ptr-to-int detail: %s", ptrsToInt[0].Detail)
	}
	intsToPtr := byKind[filcKindIntToPtr]
	if len(intsToPtr) != 1 {
		t.Fatalf("expected 1 int-to-ptr, got %d (%+v)", len(intsToPtr), sites)
	}
	if !strings.Contains(intsToPtr[0].Detail, "origin=integer") ||
		!strings.Contains(intsToPtr[0].Detail, "source_kind=local") ||
		!strings.Contains(intsToPtr[0].Detail, "via=addr") {
		t.Errorf("unexpected int-to-ptr detail: %s", intsToPtr[0].Detail)
	}
}

func TestFilcScanTaggedFields(t *testing.T) {
	src := `#include <atomic>
class Foo {
public:
    quintptr d;
    std::atomic<quintptr> data;
    QAtomicInteger<quint64> atom;
    int *p;
    int count;
};
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	fields := filcKinds(sites)[filcKindTaggedField]
	if len(fields) != 3 {
		t.Fatalf("expected 3 tagged-int-field rows, got %d (%+v)", len(fields), sites)
	}
	joined := ""
	for _, f := range fields {
		joined += f.Detail + "\n"
	}
	for _, want := range []string{
		"type=quintptr name=d atomic=false class=Foo",
		"type=std::atomic<quintptr> name=data atomic=true class=Foo",
		"type=QAtomicInteger<quint64> name=atom atomic=true class=Foo",
	} {
		if !strings.Contains(joined, want) {
			t.Errorf("missing field row %q in:\n%s", want, joined)
		}
	}
}

func TestFilcScanClean(t *testing.T) {
	src := `struct Point { int x; int y; };
int add(int a, int b) { return a + b; }
struct Buf { unsigned char data[24]; quintptr arr[2]; };
void f(Buf &b) { int *p = reinterpret_cast<int *>(b.data); (void) p; }
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	if len(sites) != 0 {
		t.Errorf("expected no sites, got %+v", sites)
	}
}

func TestFilcScanSyntaxErrorRefused(t *testing.T) {
	if _, err := FilcScan("int main( {\n"); err == nil {
		t.Fatal("expected syntax error")
	}
}

func TestFilcScanStaticCastFormsAndOrigins(t *testing.T) {
	src := `void f(int *p, quintptr id) {
    quintptr a = static_cast<quintptr>(p);
    void *b = reinterpret_cast<void *>(id);
    (void) b;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	if len(byKind[filcKindPtrToInt]) != 1 {
		t.Fatalf("expected 1 ptr-to-int, got %+v", sites)
	}
	if !strings.Contains(byKind[filcKindPtrToInt][0].Detail, "form=static_cast") ||
		!strings.Contains(byKind[filcKindPtrToInt][0].Detail, "origin=pointer") {
		t.Errorf("unexpected ptr-to-int: %s", byKind[filcKindPtrToInt][0].Detail)
	}
	if len(byKind[filcKindIntToPtr]) != 1 {
		t.Fatalf("expected 1 int-to-ptr, got %+v", sites)
	}
	detail := byKind[filcKindIntToPtr][0].Detail
	if !strings.Contains(detail, "form=reinterpret_cast") ||
		!strings.Contains(detail, "origin=integer") ||
		!strings.Contains(detail, "source_kind=local") {
		t.Errorf("unexpected int-to-ptr: %s", detail)
	}
}

func TestFilcScanIgnoresNonPointerSources(t *testing.T) {
	src := `void f(int *p) {
    quintptr a = static_cast<quintptr>(p);
    (void) a;
    (void) quintptr(1u);
    void *z = static_cast<void *>(0);
    (void) z;
}
struct Other {};
void g(Other o) {
    void *x = static_cast<void *>(o);
    (void) x;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	if len(byKind[filcKindPtrToInt]) != 1 {
		t.Errorf("expected only the pointer cast as ptr-to-int, got %+v", byKind[filcKindPtrToInt])
	}
	if len(byKind[filcKindIntToPtr]) != 0 {
		t.Errorf("expected no int-to-ptr rows, got %+v", byKind[filcKindIntToPtr])
	}
}

func TestFilcScanPointerExpressionOrigin(t *testing.T) {
	src := `struct Obs { void *next; };
void f(Obs *o, Obs &m) {
    o->next = static_cast<void *>(&m);
    void *z = static_cast<void *>(&m);
    (void) z;
}
void g(char *p) {
    void *q = reinterpret_cast<void *>(p + 1);
    (void) q;
}
void h() {
    quintptr v = static_cast<quintptr>(static_cast<unsigned long long>(3));
    (void) v;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	if len(sites) != 0 {
		t.Errorf("expected no sites, got %+v", sites)
	}
}

func TestFilcScanBlankStraySemicolonLines(t *testing.T) {
	in := "int x;\n   ;\nint y;\n"
	want := "int x;\n\nint y;\n"
	if got := filcBlankStraySemicolonLines(in); got != want {
		t.Errorf("got %q, want %q", got, want)
	}
}

func TestFilcScanTaggedExpression(t *testing.T) {
	src := `void *f(int *p) {
    return reinterpret_cast<void *>(quintptr(p) | 1);
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	if len(byKind[filcKindPtrToInt]) != 1 || len(byKind[filcKindIntToPtr]) != 1 {
		t.Fatalf("expected ptr-to-int and int-to-ptr rows, got %+v", sites)
	}
}

func TestFilcScanMixedUseIsNotRoundTrip(t *testing.T) {
	src := `#include <cstdint>
void f(int *p) {
    uintptr_t addr = (uintptr_t) p;
    addr += 8;
    int *q = (int *) addr;
    (void) q;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	if rows := filcKinds(sites)[filcKindLocalRoundTrip]; len(rows) != 0 {
		t.Errorf("mixed use must not be reported as local-roundtrip: %+v", rows)
	}
}
