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
	direct := byKind[filcKindDirectExprRoundTrip]
	if len(direct) != 1 {
		t.Fatalf("expected tagged OR cast to be direct-expr-roundtrip, got %+v", sites)
	}
	if !strings.Contains(direct[0].Detail, "math=false") {
		t.Errorf("tagged OR cast must not report alignment math: %s", direct[0].Detail)
	}
	if got := len(byKind[filcKindAlignmentRoundTrip]); got != 0 {
		t.Errorf("tagged OR cast must not be alignment-roundtrip, got %d", got)
	}
}

func TestFilcScanDirectExprRoundTrip(t *testing.T) {
	src := `#include <cstdint>
int main() {
    int x = 5;
    int *p = &x;
    void *q = (void *)(uintptr_t)p;
    (void) q;
    return 0;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	direct := byKind[filcKindDirectExprRoundTrip]
	if len(direct) != 1 {
		t.Fatalf("expected 1 direct-expr-roundtrip, got %d (%+v)", len(direct), sites)
	}
	if direct[0].Line != 5 {
		t.Errorf("unexpected line: %+v", direct[0])
	}
	for _, want := range []string{"form=c", "type=void*", "origin=pointer", "math=false", "confidence=certain"} {
		if !strings.Contains(direct[0].Detail, want) {
			t.Errorf("missing %q in detail: %s", want, direct[0].Detail)
		}
	}
	if got := len(byKind[filcKindAlignmentRoundTrip]); got != 0 {
		t.Errorf("expected no alignment-roundtrip, got %d", got)
	}
}

func TestFilcScanAlignmentRoundTrip(t *testing.T) {
	src := `#include <cstdint>
void *f(int *p) {
    return (void *)(((uintptr_t)p + 15) & ~(uintptr_t)15);
}
int *g(int *p) {
    return (int *)((uintptr_t)p & ~uintptr_t(1u));
}
void *h(int *p) {
    return (void *)(quintptr(p) | 1);
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	align := byKind[filcKindAlignmentRoundTrip]
	if len(align) != 1 {
		t.Fatalf("expected 1 alignment-roundtrip row (add/sub plus mask), got %d (%+v)", len(align), sites)
	}
	if !strings.Contains(align[0].Detail, "math=true") ||
		!strings.Contains(align[0].Detail, "origin=pointer") {
		t.Errorf("unexpected alignment detail: %s", align[0].Detail)
	}
	direct := byKind[filcKindDirectExprRoundTrip]
	if len(direct) != 2 {
		t.Fatalf("expected mask-only and tag-OR casts as direct-expr-roundtrip, got %d (%+v)", len(direct), sites)
	}
	for _, row := range direct {
		if !strings.Contains(row.Detail, "math=false") {
			t.Errorf("direct round-trip must report math=false: %s", row.Detail)
		}
	}
}

func TestFilcScanFunctionBoundary(t *testing.T) {
	src := `#include <cstdint>
uintptr_t getAddr(int *p) {
    return (uintptr_t)p;
}
quintptr getAddr2(int *p) {
    return quintptr(p);
}
void *use(int *p) {
    void *a = (void *)getAddr(p);
    void *b = reinterpret_cast<void *>(getAddr2(p));
    (void) a;
    (void) b;
    return a;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	rows := filcKinds(sites)[filcKindFunctionBoundary]
	if len(rows) != 4 {
		t.Fatalf("expected 4 function-boundary rows (2 returns, 2 call casts), got %d (%+v)", len(rows), sites)
	}
	joined := ""
	for _, r := range rows {
		joined += r.Detail + "\n"
	}
	for _, want := range []string{
		"context=return func=getAddr",
		"context=return func=getAddr2",
		"via=getAddr func=getAddr",
		"via=getAddr2 func=getAddr2",
	} {
		if !strings.Contains(joined, want) {
			t.Errorf("missing %q in:\n%s", want, joined)
		}
	}
}

func TestFilcScanNewKindsClean(t *testing.T) {
	src := `int add(int a, int b) { return a + b; }
void *id(void *p) { return p; }
void f(int *p) {
    void *q = p;
    (void) q;
}
`
	sites, err := FilcScan(src)
	if err != nil {
		t.Fatalf("FilcScan failed: %v", err)
	}
	byKind := filcKinds(sites)
	for _, kind := range []string{filcKindDirectExprRoundTrip, filcKindAlignmentRoundTrip, filcKindFunctionBoundary} {
		if len(byKind[kind]) != 0 {
			t.Errorf("expected no %s rows, got %+v", kind, byKind[kind])
		}
	}
}

func TestFilcScanOldPatternsStillReported(t *testing.T) {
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
	if len(byKind[filcKindLocalRoundTrip]) != 1 ||
		len(byKind[filcKindPtrToInt]) != 1 ||
		len(byKind[filcKindIntToPtr]) != 1 {
		t.Errorf("old kinds missing: %+v", sites)
	}
	for _, kind := range []string{filcKindDirectExprRoundTrip, filcKindAlignmentRoundTrip, filcKindFunctionBoundary} {
		if len(byKind[kind]) != 0 {
			t.Errorf("simple local round trip must not get %s: %+v", kind, byKind[kind])
		}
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
