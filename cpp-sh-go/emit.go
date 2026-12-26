// emit.go — C++ source emitter for the cpp-sh-go frontend.
//
// The emitter parses the whole translation unit with tree-sitter-cpp (the
// same parser as --parse; no lowering whitelist) and emits C++ source text.
// Untouched source bytes are emitted verbatim, so comments, preprocessor
// lines and formatting stay intact.  The emitter applies the Fil-C safe-code
// transforms before returning the text:
//
//	local pointer -> integer -> pointer round trip:
//	    uintptr_t addr = (uintptr_t) p;
//	    int *q = (int *) addr;
//	becomes:
//	    void * addr = p;
//	    int *q = (int *) addr;
//
// The integer local is replaced by pointer-typed storage, so the pointer
// capability is never dropped.  The transform is conservative: it applies
// only to a local whose every use is a cast back to a pointer (or an
// assignment from a pointer cast), and refuses when the integer is used in
// arithmetic, comparisons, calls, or any other way.
//
//	tagged pointer local:
//	    uintptr_t d = reinterpret_cast<uintptr_t>(p) | 1u;
//	    int *q = reinterpret_cast<int *>(d & ~uintptr_t(1u));
//	becomes:
//	    void * d = zorptr(p, static_cast<unsigned long>(1u));
//	    int *q = reinterpret_cast<int *>(zandptr(d, static_cast<unsigned long>(~uintptr_t(1u))));
//
// Tag-math uses (bitwise and/or/xor tag tests, masked casts, compound tag
// updates, and constant +/- tag offsets via zmkptr) are rewritten to
// <stdfil.h> helpers.  Tagged fields, atomics, unions, calls, returns and
// non-constant/other arithmetic tag math are not rewritten here.
package cppshgo

import (
	"fmt"
	"sort"
	"strings"

	sitter "github.com/smacker/go-tree-sitter"
	"github.com/smacker/go-tree-sitter/cpp"
)

// intPointerTypes are the pointer-sized integer type names the scanner and
// the Qt patches treat as pointer-capable.
var intPointerTypes = map[string]bool{
	"uintptr_t": true, "intptr_t": true,
	"quintptr": true, "qintptr": true,
	"quint64": true, "qint64": true,
	"uint64_t": true, "int64_t": true,
	"size_t": true, "ssize_t": true, "qptrdiff": true,
}

type emitEdit struct {
	start, end uint32
	text       string
}

type castInfo struct {
	node  *sitter.Node
	typ   *sitter.Node
	value *sitter.Node
	kind  string // "c", "reinterpret_cast", "static_cast"
}

type ptrVar struct {
	isPointer    bool
	constPointee bool
	ambiguous    bool
}

type ptrCandidate struct {
	nameNode *sitter.Node
	typeNode *sitter.Node
	initCast *sitter.Node // nil for an uninitialized declaration
	edits    []editDraft
}

type editDraft struct {
	start, end uint32
	text       string
}

func nodeText(n *sitter.Node, src []byte) string {
	if n == nil {
		return ""
	}
	return string(src[n.StartByte():n.EndByte()])
}

func sameNode(a, b *sitter.Node) bool {
	if a == nil || b == nil {
		return false
	}
	return a.StartByte() == b.StartByte() && a.EndByte() == b.EndByte() && a.Type() == b.Type()
}

func normalizeTypeText(s string) string {
	t := strings.Join(strings.Fields(s), "")
	for {
		changed := false
		for _, p := range []string{"const", "volatile", "std::", "::"} {
			if strings.HasPrefix(t, p) {
				t = t[len(p):]
				changed = true
			}
		}
		if !changed {
			break
		}
	}
	return t
}

func isIntPointerTypeText(s string) bool {
	return intPointerTypes[normalizeTypeText(s)]
}

func isPointerTypeText(s string) bool {
	t := strings.Join(strings.Fields(s), "")
	if !strings.Contains(t, "*") {
		return false
	}
	// Function pointers and arrays are not plain pointer casts.
	if strings.Contains(t, "(*") || strings.Contains(t, "[") || strings.Contains(t, "&") {
		return false
	}
	return true
}

// parseCast recognizes C-style casts and reinterpret_cast/static_cast.
func parseCast(n *sitter.Node, src []byte) (castInfo, bool) {
	switch n.Type() {
	case "cast_expression":
		if n.NamedChildCount() != 2 {
			return castInfo{}, false
		}
		typ := n.NamedChild(0)
		val := n.NamedChild(1)
		if typ == nil || typ.Type() != "type_descriptor" {
			return castInfo{}, false
		}
		return castInfo{node: n, typ: typ, value: val, kind: "c"}, true
	case "call_expression":
		if n.NamedChildCount() != 2 {
			return castInfo{}, false
		}
		fn := n.NamedChild(0)
		args := n.NamedChild(1)
		if fn == nil || args == nil || fn.Type() != "template_function" || args.Type() != "argument_list" {
			return castInfo{}, false
		}
		if fn.NamedChildCount() != 2 || args.NamedChildCount() != 1 {
			return castInfo{}, false
		}
		id := fn.NamedChild(0)
		if id == nil || id.Type() != "identifier" {
			return castInfo{}, false
		}
		name := nodeText(id, src)
		if name != "reinterpret_cast" && name != "static_cast" {
			return castInfo{}, false
		}
		targs := fn.NamedChild(1)
		if targs == nil || targs.Type() != "template_argument_list" || targs.NamedChildCount() != 1 {
			return castInfo{}, false
		}
		typ := targs.NamedChild(0)
		return castInfo{node: n, typ: typ, value: args.NamedChild(0), kind: name}, true
	}
	return castInfo{}, false
}

func isDeclaratorKind(t string) bool {
	switch t {
	case "identifier", "init_declarator", "pointer_declarator", "array_declarator",
		"reference_declarator", "function_declarator", "parenthesized_declarator":
		return true
	}
	return false
}

func isTypeSpecifierKind(t string) bool {
	switch t {
	case "primitive_type", "type_identifier", "qualified_identifier",
		"sized_type_specifier", "struct_specifier", "class_specifier",
		"enum_specifier", "template_type", "decltype":
		return true
	}
	return false
}

func isTypeQualifierKind(t string) bool {
	return t == "type_qualifier" || t == "storage_class_specifier"
}

// declaratorName finds the declared identifier and whether the declarator
// is a pointer declarator.
func declaratorName(n *sitter.Node, src []byte) (string, *sitter.Node, bool, *sitter.Node) {
	if n == nil {
		return "", nil, false, nil
	}
	switch n.Type() {
	case "identifier":
		return nodeText(n, src), n, false, nil
	case "field_identifier":
		return nodeText(n, src), n, false, nil
	case "init_declarator":
		if n.NamedChildCount() == 0 {
			return "", nil, false, nil
		}
		return declaratorName(n.NamedChild(0), src)
	case "pointer_declarator":
		if n.NamedChildCount() == 0 {
			return "", nil, false, nil
		}
		// The inner declarator holds the name; the outer node marks the
		// pointer level and is the anchor for a const pointee check.
		inner := n.NamedChild(int(n.NamedChildCount()) - 1)
		name, id, _, _ := declaratorName(inner, src)
		return name, id, true, n
	case "array_declarator":
		if n.NamedChildCount() == 0 {
			return "", nil, false, nil
		}
		name, id, isPtr, ptrNode := declaratorName(n.NamedChild(0), src)
		return name, id, isPtr, ptrNode
	case "reference_declarator":
		if n.NamedChildCount() == 0 {
			return "", nil, false, nil
		}
		name, id, _, _ := declaratorName(n.NamedChild(0), src)
		return name, id, false, nil
	case "parenthesized_declarator":
		if n.NamedChildCount() == 0 {
			return "", nil, false, nil
		}
		return declaratorName(n.NamedChild(0), src)
	case "function_declarator":
		if n.NamedChildCount() == 0 {
			return "", nil, false, nil
		}
		return declaratorName(n.NamedChild(0), src)
	}
	return "", nil, false, nil
}

func hasConstBefore(src []byte, from, to uint32) bool {
	t := string(src[from:to])
	for _, w := range strings.Fields(t) {
		if w == "const" {
			return true
		}
	}
	return false
}

func addPtrVar(pvars map[string]ptrVar, name string, isPtr, constPointee bool) {
	if name == "" {
		return
	}
	if old, ok := pvars[name]; ok {
		old.ambiguous = true
		pvars[name] = old
		return
	}
	pvars[name] = ptrVar{isPointer: isPtr, constPointee: constPointee}
}

// collectPtrVars records pointer-typed locals and parameters in a function,
// plus parameter names (a candidate local that shadows a parameter is
// skipped).
func collectPtrVars(fn, body *sitter.Node, src []byte) (map[string]ptrVar, map[string]bool, *sitter.Node) {
	pvars := map[string]ptrVar{}
	paramNames := map[string]bool{}
	var fdecl *sitter.Node
	var findDecl func(*sitter.Node, bool)
	findDecl = func(n *sitter.Node, top bool) {
		if n == nil || (!top && sameNode(n, body)) {
			return
		}
		if n.Type() == "function_declarator" && fdecl == nil {
			fdecl = n
			return
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			findDecl(n.NamedChild(i), false)
		}
	}
	findDecl(fn, true)

	if fdecl != nil {
		for i := 0; i < int(fdecl.NamedChildCount()); i++ {
			c := fdecl.NamedChild(i)
			if c.Type() != "parameter_list" {
				continue
			}
			for j := 0; j < int(c.NamedChildCount()); j++ {
				param := c.NamedChild(j)
				if param.Type() != "parameter_declaration" && param.Type() != "optional_parameter_declaration" {
					continue
				}
				var d *sitter.Node
				for k := 0; k < int(param.NamedChildCount()); k++ {
					ch := param.NamedChild(k)
					if isDeclaratorKind(ch.Type()) {
						d = ch
						break
					}
				}
				if d == nil {
					continue
				}
				name, _, isPtr, ptrNode := declaratorName(d, src)
				if name != "" {
					paramNames[name] = true
				}
				constPointee := false
				if isPtr && ptrNode != nil {
					constPointee = hasConstBefore(src, param.StartByte(), ptrNode.StartByte())
				}
				addPtrVar(pvars, name, isPtr, constPointee)
			}
		}
	}

	// Local variable declarations in the body (including nested blocks and
	// for-init declarations).  Lambda bodies are included on purpose: a name
	// declared there collides and makes the map conservative.
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "declaration" {
			for i := 0; i < int(n.NamedChildCount()); i++ {
				ch := n.NamedChild(i)
				if !isDeclaratorKind(ch.Type()) {
					continue
				}
				name, _, isPtr, ptrNode := declaratorName(ch, src)
				constPointee := false
				if isPtr && ptrNode != nil {
					constPointee = hasConstBefore(src, n.StartByte(), ptrNode.StartByte())
				}
				addPtrVar(pvars, name, isPtr, constPointee)
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(body)
	return pvars, paramNames, fdecl
}

// collectCandidates finds integer-typed local declarations that can hold a
// pointer without loss.  Lambdas are skipped: their locals have their own
// captures and scopes.
func collectCandidates(body *sitter.Node, src []byte) map[string][]*ptrCandidate {
	out := map[string][]*ptrCandidate{}
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "lambda_expression" {
			return
		}
		if n.Type() == "declaration" {
			var typeNodes, declNodes []*sitter.Node
			bad := false
			for i := 0; i < int(n.NamedChildCount()); i++ {
				ch := n.NamedChild(i)
				switch {
				case isTypeQualifierKind(ch.Type()):
					bad = true // const/volatile/static/... keep the declaration untouched
				case isTypeSpecifierKind(ch.Type()):
					typeNodes = append(typeNodes, ch)
				case isDeclaratorKind(ch.Type()):
					declNodes = append(declNodes, ch)
				default:
					bad = true
				}
			}
			if !bad && len(typeNodes) == 1 && len(declNodes) == 1 && isIntPointerTypeText(nodeText(typeNodes[0], src)) {
				d := declNodes[0]
				var nameNode *sitter.Node
				var initCast *sitter.Node
				ok := true
				switch d.Type() {
				case "identifier":
					nameNode = d
				case "init_declarator":
					if d.NamedChildCount() < 2 || d.NamedChild(0).Type() != "identifier" {
						ok = false
					} else {
						nameNode = d.NamedChild(0)
						initCast = d.NamedChild(1)
					}
				default:
					ok = false
				}
				if ok && nameNode != nil {
					name := nodeText(nameNode, src)
					c := &ptrCandidate{nameNode: nameNode, typeNode: typeNodes[0], initCast: initCast}
					out[name] = append(out[name], c)
				}
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(body)
	return out
}

func unwrapParens(n *sitter.Node) *sitter.Node {
	for n != nil && n.Type() == "parenthesized_expression" && n.NamedChildCount() == 1 {
		n = n.NamedChild(0)
	}
	return n
}

// pointerSourceInfo checks that expr is a pointer-typed local identifier and
// returns whether the pointee is const.
func pointerSourceInfo(expr *sitter.Node, src []byte, pvars map[string]ptrVar) (bool, bool) {
	e := unwrapParens(expr)
	if e == nil || e.Type() != "identifier" {
		return false, false
	}
	pv, ok := pvars[nodeText(e, src)]
	if !ok || !pv.isPointer || pv.ambiguous {
		return false, false
	}
	return pv.constPointee, true
}

// classifyUse returns how the identifier node is used:
//
//	"decl"       — the declaration's own name
//	"cast"       — value of a cast (castInfo says int or pointer target)
//	"assign-lhs" — LHS of a simple assignment
//	"other"      — anything else (the transform refuses the candidate)
func classifyUse(u *sitter.Node, src []byte, nameNode *sitter.Node) (string, castInfo, *sitter.Node) {
	if nameNode != nil && sameNode(u, nameNode) {
		return "decl", castInfo{}, nil
	}
	top := u
	for {
		p := top.Parent()
		if p != nil && p.Type() == "parenthesized_expression" && p.NamedChildCount() == 1 && sameNode(p.NamedChild(0), top) {
			top = p
			continue
		}
		break
	}
	p := top.Parent()
	if p == nil {
		return "other", castInfo{}, nil
	}
	switch p.Type() {
	case "cast_expression":
		if ci, ok := parseCast(p, src); ok && sameNode(ci.value, top) {
			return "cast", ci, nil
		}
	case "argument_list":
		pp := p.Parent()
		if pp != nil && pp.Type() == "call_expression" {
			if ci, ok := parseCast(pp, src); ok && sameNode(ci.value, top) {
				return "cast", ci, nil
			}
		}
	case "assignment_expression":
		if p.NamedChildCount() == 2 && sameNode(p.NamedChild(0), top) {
			op := strings.TrimSpace(string(src[p.NamedChild(0).EndByte():p.NamedChild(1).StartByte()]))
			if op == "=" {
				return "assign-lhs", castInfo{}, p
			}
		}
	}
	return "other", castInfo{}, nil
}

func collectUses(body *sitter.Node, name string, src []byte) []*sitter.Node {
	var out []*sitter.Node
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "identifier" && nodeText(n, src) == name {
			out = append(out, n)
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(body)
	return out
}

// validatePointerCast checks that ci is an integer cast of a pointer source
// and returns that source's constness plus the source node.
func validatePointerCast(ci castInfo, src []byte, pvars map[string]ptrVar) (bool, *sitter.Node) {
	if !isIntPointerTypeText(nodeText(ci.typ, src)) {
		return false, nil
	}
	constPointee, ok := pointerSourceInfo(ci.value, src, pvars)
	if !ok {
		return false, nil
	}
	return constPointee, ci.value
}

// planCandidate edits one candidate declaration, or returns nil if the
// candidate is not safe to rewrite.
func planCandidate(c *ptrCandidate, body *sitter.Node, src []byte, pvars map[string]ptrVar) []editDraft {
	name := nodeText(c.nameNode, src)
	uses := collectUses(body, name, src)
	var drafts []editDraft
	anySourceConst := false
	ptrCastCount := 0
	hasWrite := false
	needsCOnly := false

	if c.initCast != nil {
		ci, ok := parseCast(unwrapParens(c.initCast), src)
		if !ok {
			return nil
		}
		constSrc, srcExpr := validatePointerCast(ci, src, pvars)
		if srcExpr == nil {
			return nil
		}
		anySourceConst = anySourceConst || constSrc
		if ci.kind != "c" {
			needsCOnly = needsCOnly || constSrc
		}
		drafts = append(drafts, editDraft{start: ci.node.StartByte(), end: ci.node.EndByte(), text: nodeText(srcExpr, src)})
		hasWrite = true
	}

	for _, u := range uses {
		kind, ci, asg := classifyUse(u, src, c.nameNode)
		switch kind {
		case "decl":
			continue
		case "cast":
			if !isPointerTypeText(nodeText(ci.typ, src)) {
				return nil // used as an integer (or another type), not a pointer
			}
			ptrCastCount++
			if ci.kind != "c" {
				needsCOnly = needsCOnly || true // resolved after constness is known
			}
		case "assign-lhs":
			rhs := unwrapParens(asg.NamedChild(1))
			rci, ok := parseCast(rhs, src)
			if !ok {
				return nil
			}
			constSrc, srcExpr := validatePointerCast(rci, src, pvars)
			if srcExpr == nil {
				return nil
			}
			anySourceConst = anySourceConst || constSrc
			drafts = append(drafts, editDraft{start: rci.node.StartByte(), end: rci.node.EndByte(), text: nodeText(srcExpr, src)})
			hasWrite = true
		default:
			return nil // arithmetic, comparison, call argument, return, ...
		}
	}
	if !hasWrite || ptrCastCount == 0 {
		return nil
	}
	if anySourceConst {
		// A const-pointee source must live in `const void *`.  Only a
		// C-style cast can cast that back to a mutable pointer type.
		for _, u := range uses {
			kind, ci, _ := classifyUse(u, src, c.nameNode)
			if kind == "cast" && ci.kind != "c" {
				return nil
			}
		}
	}
	_ = needsCOnly
	storage := "void *"
	if anySourceConst {
		storage = "const void *"
	}
	drafts = append(drafts, editDraft{start: c.typeNode.StartByte(), end: c.typeNode.EndByte(), text: storage})
	return drafts
}

// planEdits walks every function definition and plans the safe rewrites.
func planEdits(root *sitter.Node, src []byte) [][]editDraft {
	var groups [][]editDraft
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "function_definition" {
			var body *sitter.Node
			for i := 0; i < int(n.NamedChildCount()); i++ {
				c := n.NamedChild(i)
				if c.Type() == "compound_statement" {
					body = c
				}
			}
			if body != nil {
				pvars, paramNames, _ := collectPtrVars(n, body, src)
				cands := collectCandidates(body, src)
				names := make([]string, 0, len(cands))
				for name := range cands {
					names = append(names, name)
				}
				sort.Strings(names)
				for _, name := range names {
					list := cands[name]
					if len(list) != 1 || paramNames[name] {
						continue // ambiguous/shadowed name
					}
					if d := planCandidate(list[0], body, src, pvars); len(d) > 0 {
						groups = append(groups, d)
					}
				}
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(root)
	return groups
}

func applyEdits(src []byte, edits []emitEdit) (string, error) {
	sort.Slice(edits, func(i, j int) bool {
		if edits[i].start != edits[j].start {
			return edits[i].start < edits[j].start
		}
		return edits[i].end < edits[j].end
	})
	var sb strings.Builder
	pos := uint32(0)
	for _, e := range edits {
		if e.start < pos || e.end < e.start || e.end > uint32(len(src)) {
			return "", fmt.Errorf("emitter: overlapping or invalid edit at byte %d", e.start)
		}
		sb.Write(src[pos:e.start])
		sb.WriteString(e.text)
		pos = e.end
	}
	sb.Write(src[pos:])
	return sb.String(), nil
}

// EmitCpp parses C++ source and returns C++ source text with the Fil-C
// safe-local-pointer transforms applied.  Syntax errors and unsupported
// constructs refuse loudly; untouched text is emitted byte-for-byte.
func EmitCpp(src string) (string, error) {
	parser := sitter.NewParser()
	parser.SetLanguage(cpp.GetLanguage())
	tree := parser.Parse(nil, []byte(src))
	if tree == nil {
		return "", fmt.Errorf("emitter: tree-sitter parse failed")
	}
	defer tree.Close()
	root := tree.RootNode()
	if err := syntaxCheck(root); err != nil {
		return "", err
	}
	type editGroup struct {
		drafts []editDraft
		tagged bool
	}
	var groups []editGroup
	for _, g := range planEdits(root, []byte(src)) {
		groups = append(groups, editGroup{drafts: g})
	}
	for _, g := range planTaggedEdits(root, []byte(src)) {
		groups = append(groups, editGroup{drafts: g, tagged: true})
	}
	// Accept a candidate only when none of its edits overlap an accepted one.
	var accepted []emitEdit
	acceptedTagged := false
	sort.SliceStable(groups, func(i, j int) bool {
		return minEditStart(groups[i].drafts) < minEditStart(groups[j].drafts)
	})
	for _, g := range groups {
		edits := make([]emitEdit, 0, len(g.drafts))
		for _, d := range g.drafts {
			edits = append(edits, emitEdit{start: d.start, end: d.end, text: d.text})
		}
		ok := true
		for _, e := range edits {
			for _, a := range accepted {
				if e.start < a.end && a.start < e.end {
					ok = false
					break
				}
			}
			if !ok {
				break
			}
		}
		if ok {
			accepted = append(accepted, edits...)
			if g.tagged {
				acceptedTagged = true
			}
		}
	}
	if acceptedTagged && !hasStdfilInclude(src) {
		accepted = append(accepted, emitEdit{start: 0, end: 0, text: taggedHelpersPreamble})
	}
	if len(accepted) == 0 {
		return src, nil
	}
	return applyEdits([]byte(src), accepted)
}

func minEditStart(g []editDraft) uint32 {
	m := g[0].start
	for _, d := range g[1:] {
		if d.start < m {
			m = d.start
		}
	}
	return m
}

// ---------------------------------------------------------------------------
// Tagged pointer transform
//
// A pointer-sized integer local that holds a pointer with low-bit tags can
// become pointer-typed storage (void *) if every use of the local is a
// pointer cast, a comparison/tag test, or a tag-preserving update.  The tag
// math is rewritten to the Fil-C <stdfil.h> helpers (zorptr, zandptr,
// zxorptr, zmkptr) so the capability is never dropped.  Constant tag updates
// with + and - (for example `d += 1U << 4`) are rewritten to zmkptr on the
// pointer-typed storage.  A compound `+=`/`-=` only rewrites when the local
// also has a bitwise tag operation or a masked pointer cast, so a plain
// `addr += 8` offset stays refused.  Anything else (non-constant arithmetic,
// calls, returns, unknown masks, function boundaries) refuses the candidate.

type byteRange struct {
	start, end uint32
}

func inBytes(r byteRange, n *sitter.Node) bool {
	return n.StartByte() >= r.start && n.EndByte() <= r.end
}

const taggedHelpersPreamble = `#if defined(__PIZLONATOR_WAS_HERE__)
#include <stdfil.h>
#else
#ifndef FILC_EMIT_PTR_HELPERS
#define FILC_EMIT_PTR_HELPERS
static inline void *zorptr(void *ptr, unsigned long bits) { return (void *)((unsigned long)ptr | bits); }
static inline void *zandptr(void *ptr, unsigned long bits) { return (void *)((unsigned long)ptr & bits); }
static inline void *zxorptr(void *ptr, unsigned long bits) { return (void *)((unsigned long)ptr ^ bits); }
static inline void *zmkptr(void *object, unsigned long address) { (void)object; return (void *)address; }
#endif
#endif
`

func hasStdfilInclude(src string) bool {
	for _, line := range strings.Split(src, "\n") {
		s := strings.TrimSpace(line)
		if !strings.HasPrefix(s, "#") {
			continue
		}
		rest := strings.TrimSpace(strings.TrimPrefix(s, "#"))
		if !strings.HasPrefix(rest, "include") {
			continue
		}
		r := strings.TrimSpace(strings.TrimPrefix(rest, "include"))
		if strings.HasPrefix(r, "<stdfil.h>") || strings.HasPrefix(r, "\"stdfil.h\"") {
			return true
		}
	}
	return false
}

func climbParens(n *sitter.Node) *sitter.Node {
	top := n
	for {
		p := top.Parent()
		if p == nil || p.Type() != "parenthesized_expression" || p.NamedChildCount() != 1 || !sameNode(p.NamedChild(0), top) {
			return top
		}
		top = p
	}
}

func binaryOp(n *sitter.Node, src []byte) string {
	if n == nil || n.Type() != "binary_expression" || n.NamedChildCount() != 2 {
		return ""
	}
	return strings.TrimSpace(string(src[n.NamedChild(0).EndByte():n.NamedChild(1).StartByte()]))
}

func unaryOp(n *sitter.Node, src []byte) string {
	if n == nil || n.Type() != "unary_expression" || n.NamedChildCount() < 1 {
		return ""
	}
	return strings.TrimSpace(string(src[n.StartByte():n.NamedChild(0).StartByte()]))
}

// parseIntCast recognizes C-style casts and static_cast/reinterpret_cast to a
// pointer-sized integer type, plus the Qt functional-cast form quintptr(x).
func parseIntCast(n *sitter.Node, src []byte) (castInfo, bool) {
	if n == nil {
		return castInfo{}, false
	}
	if ci, ok := parseCast(n, src); ok {
		if isIntPointerTypeText(nodeText(ci.typ, src)) {
			return ci, true
		}
		return castInfo{}, false
	}
	if n.Type() == "call_expression" && n.NamedChildCount() == 2 {
		fn, args := n.NamedChild(0), n.NamedChild(1)
		typeName := ""
		switch fn.Type() {
		case "identifier", "primitive_type", "type_identifier", "sized_type_specifier":
			typeName = nodeText(fn, src)
		case "parenthesized_expression":
			if fn.NamedChildCount() == 1 && fn.NamedChild(0).Type() == "identifier" {
				typeName = nodeText(fn.NamedChild(0), src)
			}
		}
		if typeName != "" && args.Type() == "argument_list" && args.NamedChildCount() == 1 && isIntPointerTypeText(typeName) {
			return castInfo{node: n, typ: fn, value: args.NamedChild(0), kind: "functional"}, true
		}
	}
	return castInfo{}, false
}

func pointerCastTypeText(ci castInfo, src []byte) (string, bool) {
	t := strings.TrimSpace(nodeText(ci.typ, src))
	if !isPointerTypeText(t) {
		return "", false
	}
	return t, true
}

// castOfValue returns the cast whose value is n (C-style or static/reinterpret).
func castOfValue(n *sitter.Node, src []byte) (castInfo, bool) {
	if n == nil {
		return castInfo{}, false
	}
	p := n.Parent()
	if p == nil {
		return castInfo{}, false
	}
	if p.Type() == "cast_expression" {
		if ci, ok := parseCast(p, src); ok && sameNode(ci.value, n) {
			return ci, true
		}
	}
	if p.Type() == "argument_list" && p.NamedChildCount() == 1 && p.Parent() != nil && p.Parent().Type() == "call_expression" {
		if ci, ok := parseCast(p.Parent(), src); ok && sameNode(ci.value, n) {
			return ci, true
		}
	}
	return castInfo{}, false
}

func walkIdents(n *sitter.Node, src []byte, visit func(string) bool) bool {
	if n == nil {
		return true
	}
	if n.Type() == "identifier" {
		if !visit(nodeText(n, src)) {
			return false
		}
	}
	for i := 0; i < int(n.NamedChildCount()); i++ {
		if !walkIdents(n.NamedChild(i), src, visit) {
			return false
		}
	}
	return true
}

func exprHasIdent(n *sitter.Node, src []byte, name string) bool {
	found := false
	walkIdents(n, src, func(id string) bool {
		if id == name {
			found = true
			return false
		}
		return true
	})
	return found
}

func exprUsesPointerVars(n *sitter.Node, src []byte, pvars map[string]ptrVar) bool {
	found := false
	walkIdents(n, src, func(id string) bool {
		if pv, ok := pvars[id]; ok && pv.isPointer {
			found = true
			return false
		}
		return true
	})
	return found
}

func isRawZeroNull(n *sitter.Node, src []byte) bool {
	e := unwrapParens(n)
	if e == nil {
		return false
	}
	switch e.Type() {
	case "number_literal":
		t := nodeText(e, src)
		if len(t) == 0 || t[0] != '0' {
			return false
		}
		for i := 1; i < len(t); i++ {
			c := t[i]
			if c != 'u' && c != 'U' && c != 'l' && c != 'L' {
				return false
			}
		}
		return true
	case "null":
		return true
	case "identifier":
		return nodeText(e, src) == "NULL"
	}
	return false
}

func isZeroNullConst(n *sitter.Node, src []byte) bool {
	e := unwrapParens(n)
	if isRawZeroNull(e, src) {
		return true
	}
	if ci, ok := parseIntCast(e, src); ok {
		return isRawZeroNull(ci.value, src)
	}
	return false
}

func ptrSourceText(expr *sitter.Node, src []byte, pvars map[string]ptrVar) (string, bool) {
	e := unwrapParens(expr)
	if e == nil || e.Type() != "identifier" {
		return "", false
	}
	constPointee, ok := pointerSourceInfo(expr, src, pvars)
	if !ok {
		return "", false
	}
	name := nodeText(e, src)
	if constPointee {
		return "const_cast<void *>(static_cast<const void *>(" + name + "))", true
	}
	return name, true
}

// isTagConstTypeText reports whether a cast target names a scalar integer
// type allowed inside a constant tag offset expression.
func isTagConstTypeText(s string) bool {
	t := normalizeTypeText(s)
	switch t {
	case "uintptr_t", "intptr_t", "quintptr", "qintptr", "uint64_t", "int64_t",
		"quint64", "qint64", "size_t", "ssize_t", "quintptr_t", "qptrdiff",
		"int8_t", "uint8_t", "int16_t", "uint16_t", "int32_t", "uint32_t",
		"unsigned", "unsignedint", "unsignedlong", "unsignedlonglong",
		"unsignedshort", "unsignedchar", "int", "long", "longlong",
		"short", "char", "signedchar", "signed", "signedint", "ulong",
		"uint", "ushort", "uchar", "bool":
		return true
	}
	return false
}

// isTagConstExpr reports whether n is an integer constant expression made of
// literals, integer casts, parentheses, unary + - ~, and arithmetic/bitwise
// binary operators.  A plain identifier (a variable, parameter or field) is
// not constant and is refused.
func isTagConstExpr(n *sitter.Node, src []byte) bool {
	n = unwrapParens(n)
	if n == nil {
		return false
	}
	switch n.Type() {
	case "number_literal", "true", "false":
		return true
	case "unary_expression":
		switch unaryOp(n, src) {
		case "+", "-", "~":
			return n.NamedChildCount() == 1 && isTagConstExpr(n.NamedChild(0), src)
		}
		return false
	case "binary_expression":
		switch binaryOp(n, src) {
		case "+", "-", "*", "/", "%", "<<", ">>", "|", "&", "^":
			return n.NamedChildCount() == 2 &&
				isTagConstExpr(n.NamedChild(0), src) &&
				isTagConstExpr(n.NamedChild(1), src)
		}
		return false
	case "cast_expression":
		ci, ok := parseCast(n, src)
		if !ok || !isTagConstTypeText(nodeText(ci.typ, src)) {
			return false
		}
		return isTagConstExpr(ci.value, src)
	case "call_expression":
		if ci, ok := parseIntCast(n, src); ok {
			return isTagConstExpr(ci.value, src)
		}
		if n.NamedChildCount() == 2 {
			fn, args := n.NamedChild(0), n.NamedChild(1)
			name := strings.TrimSpace(nodeText(fn, src))
			if args.Type() == "argument_list" && args.NamedChildCount() == 1 &&
				isTagConstTypeText(name) {
				return isTagConstExpr(args.NamedChild(0), src)
			}
		}
		return false
	}
	return false
}

// renderTaggedValue rewrites a tagged pointer initializer/value expression.
// It returns the replacement text, whether the value is a fresh pointer cast
// (a real pointer write), whether tag math was used, and whether the form is
// recognized.
func renderTaggedValue(n *sitter.Node, src []byte, pvars map[string]ptrVar, selfName string) (string, bool, bool, bool) {
	e := unwrapParens(n)
	if e == nil {
		return "", false, false, false
	}
	if isZeroNullConst(e, src) {
		return "nullptr", false, false, true
	}
	if e.Type() == "binary_expression" && e.NamedChildCount() == 2 {
		left, right := e.NamedChild(0), e.NamedChild(1)
		op := binaryOp(e, src)
		type ptrSide struct {
			text string
			ok   bool
			cast bool
		}
		tryPtr := func(x *sitter.Node) ptrSide {
			ux := unwrapParens(x)
			if ci, ok := parseIntCast(ux, src); ok {
				if txt, ok2 := ptrSourceText(ci.value, src, pvars); ok2 {
					return ptrSide{text: txt, ok: true, cast: true}
				}
			}
			if selfName != "" && ux != nil && ux.Type() == "identifier" && nodeText(ux, src) == selfName {
				return ptrSide{text: selfName, ok: true}
			}
			return ptrSide{}
		}
		if op == "+" || op == "-" {
			// Constant tag offset on a pointer source: `(uintptr_t)p + N`
			// (or `d + N` when selfName is the pointer-typed local).
			// Rewritten to zmkptr so the pointer capability stays with
			// the base object while the address gains the tag offset.
			ps := tryPtr(left)
			if !ps.ok {
				return "", false, false, false
			}
			if (selfName != "" && exprHasIdent(right, src, selfName)) ||
				exprUsesPointerVars(right, src, pvars) || !isTagConstExpr(right, src) {
				return "", false, false, false
			}
			text := "zmkptr(" + ps.text + ", reinterpret_cast<unsigned long>(" + ps.text + ") " + op + " static_cast<unsigned long>(" + nodeText(right, src) + "))"
			return text, ps.cast, true, true
		}
		if op == "|" || op == "&" || op == "^" {
			ps := tryPtr(left)
			var bits *sitter.Node
			if ps.ok {
				bits = right
			} else {
				ps = tryPtr(right)
				if ps.ok {
					bits = left
				}
			}
			if ps.ok && bits != nil {
				if selfName != "" && exprHasIdent(bits, src, selfName) {
					return "", false, false, false
				}
				if exprUsesPointerVars(bits, src, pvars) {
					return "", false, false, false
				}
				helper := "zorptr"
				if op == "&" {
					helper = "zandptr"
				} else if op == "^" {
					helper = "zxorptr"
				}
				return helper + "(" + ps.text + ", static_cast<unsigned long>(" + nodeText(bits, src) + "))", ps.cast, true, true
			}
		}
		return "", false, false, false
	}
	if ci, ok := parseIntCast(e, src); ok {
		if txt, ok2 := ptrSourceText(ci.value, src, pvars); ok2 {
			return txt, true, false, true
		}
	}
	return "", false, false, false
}

func isBoolOrCompareContext(n *sitter.Node, src []byte) bool {
	p := n.Parent()
	if p == nil {
		return false
	}
	switch p.Type() {
	case "condition_clause":
		return true
	case "binary_expression":
		switch binaryOp(p, src) {
		case "==", "!=", "<", ">", "<=", ">=", "&&", "||":
			return true
		}
	case "unary_expression":
		return unaryOp(p, src) == "!"
	case "conditional_expression":
		return p.NamedChildCount() > 0 && sameNode(p.NamedChild(0), n)
	}
	return false
}

// planTaggedCandidate rewrites one tagged integer local, or returns nil if the
// candidate is not safe to rewrite.
func planTaggedCandidate(c *ptrCandidate, body *sitter.Node, src []byte, pvars map[string]ptrVar) []editDraft {
	name := nodeText(c.nameNode, src)
	typeText := strings.TrimSpace(nodeText(c.typeNode, src))
	var drafts []editDraft
	hasRealPointerWrite := false
	hasTagged := false

	if c.initCast != nil {
		text, realPtr, tagged, ok := renderTaggedValue(c.initCast, src, pvars, "")
		if !ok {
			return nil
		}
		drafts = append(drafts, editDraft{start: c.initCast.StartByte(), end: c.initCast.EndByte(), text: text})
		hasRealPointerWrite = hasRealPointerWrite || realPtr
		hasTagged = hasTagged || tagged
	}

	uses := collectUses(body, name, src)
	var handled []byteRange
	isHandled := func(n *sitter.Node) bool {
		for _, r := range handled {
			if inBytes(r, n) {
				return true
			}
		}
		return false
	}

	for _, u := range uses {
		if sameNode(u, c.nameNode) || isHandled(u) {
			continue
		}
		top := climbParens(u)
		p := top.Parent()
		if p == nil {
			return nil
		}

		// A masked pointer cast: reinterpret_cast<T*>(x & mask) etc.
		if p.Type() == "binary_expression" && binaryOp(p, src) == "&" {
			left, right := p.NamedChild(0), p.NamedChild(1)
			var mask *sitter.Node
			if sameNode(left, top) {
				mask = right
			} else if sameNode(right, top) {
				mask = left
			}
			if mask == nil {
				return nil
			}
			if exprHasIdent(mask, src, name) || exprUsesPointerVars(mask, src, pvars) {
				return nil
			}
			btop := climbParens(p)
			if ci, ok := castOfValue(btop, src); ok {
				if _, isPtr := pointerCastTypeText(ci, src); isPtr {
					text := "zandptr(" + name + ", static_cast<unsigned long>(" + nodeText(mask, src) + "))"
					drafts = append(drafts, editDraft{start: btop.StartByte(), end: btop.EndByte(), text: text})
					hasTagged = true
					continue
				}
				return nil
			}
			if !isBoolOrCompareContext(btop, src) {
				return nil
			}
			text := "(reinterpret_cast<" + typeText + ">(" + name + ") & static_cast<unsigned long>(" + nodeText(mask, src) + "))"
			drafts = append(drafts, editDraft{start: p.StartByte(), end: p.EndByte(), text: text})
			hasTagged = true
			continue
		}

		// A direct cast of the value.
		if ci, ok := castOfValue(top, src); ok {
			if _, isPtr := pointerCastTypeText(ci, src); isPtr {
				continue
			}
			return nil
		}

		switch p.Type() {
		case "assignment_expression":
			if p.NamedChildCount() != 2 || !sameNode(top, p.NamedChild(0)) {
				return nil
			}
			lhs, rhs := p.NamedChild(0), p.NamedChild(1)
			op := strings.TrimSpace(string(src[lhs.EndByte():rhs.StartByte()]))
			switch op {
			case "=":
				text, realPtr, tagged, ok := renderTaggedValue(rhs, src, pvars, name)
				if !ok {
					return nil
				}
				drafts = append(drafts, editDraft{start: rhs.StartByte(), end: rhs.EndByte(), text: text})
				hasRealPointerWrite = hasRealPointerWrite || realPtr
				hasTagged = hasTagged || tagged
				handled = append(handled, byteRange{rhs.StartByte(), rhs.EndByte()})
			case "|=", "&=", "^=":
				if exprHasIdent(rhs, src, name) || exprUsesPointerVars(rhs, src, pvars) {
					return nil
				}
				helper := "zorptr"
				if op == "&=" {
					helper = "zandptr"
				} else if op == "^=" {
					helper = "zxorptr"
				}
				text := name + " = " + helper + "(" + name + ", static_cast<unsigned long>(" + nodeText(rhs, src) + "))"
				drafts = append(drafts, editDraft{start: p.StartByte(), end: p.EndByte(), text: text})
				hasTagged = true
				handled = append(handled, byteRange{p.StartByte(), p.EndByte()})
			case "+=", "-=":
				// Constant tag arithmetic keeps the base pointer capability
				// through zmkptr.  It is not itself a tag witness: a local
				// with only `+= N` (plain pointer offset) stays refused
				// unless another use masks or tags the value.
				if exprHasIdent(rhs, src, name) || exprUsesPointerVars(rhs, src, pvars) || !isTagConstExpr(rhs, src) {
					return nil
				}
				sign := "+"
				if op == "-=" {
					sign = "-"
				}
				text := name + " = zmkptr(" + name + ", reinterpret_cast<unsigned long>(" + name + ") " + sign + " static_cast<unsigned long>(" + nodeText(rhs, src) + "))"
				drafts = append(drafts, editDraft{start: p.StartByte(), end: p.EndByte(), text: text})
				handled = append(handled, byteRange{p.StartByte(), p.EndByte()})
			default:
				return nil
			}
		case "binary_expression":
			op := binaryOp(p, src)
			left, right := p.NamedChild(0), p.NamedChild(1)
			var other *sitter.Node
			if sameNode(left, top) {
				other = right
			} else if sameNode(right, top) {
				other = left
			} else {
				return nil
			}
			switch op {
			case "&&", "||":
				// A pointer used in a logical test converts to bool.
			case "==", "!=":
				if !isRawZeroNull(other, src) {
					return nil
				}
			default:
				return nil
			}
		case "unary_expression":
			if unaryOp(p, src) != "!" {
				return nil
			}
		case "condition_clause":
			// A pointer used as a condition converts to bool.
		case "conditional_expression":
			if p.NamedChildCount() == 0 || !sameNode(p.NamedChild(0), top) {
				return nil
			}
		default:
			return nil
		}
	}
	if !hasRealPointerWrite || !hasTagged {
		return nil
	}
	drafts = append(drafts, editDraft{start: c.typeNode.StartByte(), end: c.typeNode.EndByte(), text: "void *"})
	return drafts
}

// planTaggedEdits walks every function definition and plans the tagged pointer
// rewrites.
func planTaggedEdits(root *sitter.Node, src []byte) [][]editDraft {
	var groups [][]editDraft
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "function_definition" {
			var body *sitter.Node
			for i := 0; i < int(n.NamedChildCount()); i++ {
				c := n.NamedChild(i)
				if c.Type() == "compound_statement" {
					body = c
				}
			}
			if body != nil {
				pvars, paramNames, _ := collectPtrVars(n, body, src)
				cands := collectCandidates(body, src)
				names := make([]string, 0, len(cands))
				for name := range cands {
					names = append(names, name)
				}
				sort.Strings(names)
				for _, name := range names {
					list := cands[name]
					if len(list) != 1 || paramNames[name] {
						continue
					}
					if d := planTaggedCandidate(list[0], body, src, pvars); len(d) > 0 {
						groups = append(groups, d)
					}
				}
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(root)
	return groups
}
