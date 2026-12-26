// filc_scan.go — tree-sitter Fil-C unsafe-idiom scanner for the cpp-sh-go
// frontend.
//
// The scanner parses the whole file with tree-sitter-cpp (the same parser
// as --parse, no lowering whitelist) and reports the source patterns that
// lose or re-tag pointer capabilities under Fil-C:
//
//	ptr-to-int       pointer cast to a pointer-sized integer
//	int-to-ptr       pointer-sized integer (or other expression) cast to a pointer
//	tagged-int-field pointer-sized integer field in a class/struct/union,
//	                 including std::atomic<quintptr>/QAtomicInteger forms
//	local-roundtrip  local pointer->integer->pointer where every use is cast
//	                 back to a pointer
//
// It is source-conservative: each row carries an origin/confidence field,
// and uncertain sites are kept with confidence=uncertain rather than hidden.
// It does not rewrite any source.
package cppshgo

import (
	"bytes"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"

	sitter "github.com/smacker/go-tree-sitter"
	"github.com/smacker/go-tree-sitter/cpp"
)

// FilcSite is one reported Fil-C unsafe-idiom row.
type FilcSite struct {
	File   string
	Line   int
	Col    int
	Kind   string
	Detail string
}

const (
	filcKindPtrToInt            = "ptr-to-int"
	filcKindIntToPtr            = "int-to-ptr"
	filcKindTaggedField         = "tagged-int-field"
	filcKindLocalRoundTrip      = "local-roundtrip"
	filcKindDirectExprRoundTrip = "direct-expr-roundtrip"
	filcKindAlignmentRoundTrip  = "alignment-roundtrip"
	filcKindFunctionBoundary    = "function-boundary"
)

type filcTypeClass int

const (
	filcClassUnknown filcTypeClass = iota
	filcClassPointer
	filcClassIntPtr
	filcClassInteger
	filcClassOther
)

// filcIntPtrTypes is the pointer-sized integer type set the Qt port and the
// heuristic Python scanner treat as pointer-capable.  Kept local so the
// scanner does not depend on the emitter's tables.
var filcIntPtrTypes = map[string]bool{
	"uintptr_t": true, "intptr_t": true,
	"quintptr": true, "qintptr": true,
	"quint64": true, "qint64": true,
	"uint64_t": true, "int64_t": true,
	"size_t": true, "ssize_t": true, "qptrdiff": true,
	"quintptr_t": true,
}

var filcIntegerTypeRe = regexp.MustCompile(`\b(?:u?int(?:8|16|32|64|ptr)?_t|int|long|short|char|signed|unsigned|size_t|ssize_t|ptrdiff_t|qsizetype|qptrdiff|qint8|qint16|qint32|qint64|quint8|quint16|quint32|quint64|uint|ulong|ushort|uchar|bool|wchar_t)\b`)

type filcDeclInfo struct {
	cls       filcTypeClass
	atomic    bool
	field     bool
	typeText  string
	ambiguous bool
}

type filcCast struct {
	node  *sitter.Node
	typ   *sitter.Node
	value *sitter.Node
	form  string
}

type filcScanner struct {
	src       []byte
	file      string
	fileScope map[string]filcDeclInfo
	scopes    map[uint32]map[string]filcDeclInfo
	sites     []FilcSite
}

func filcNodeText(n *sitter.Node, src []byte) string {
	if n == nil {
		return ""
	}
	start, end := n.StartByte(), n.EndByte()
	if start > end || int(end) > len(src) {
		return ""
	}
	return string(src[start:end])
}

func filcSameNode(a, b *sitter.Node) bool {
	if a == nil || b == nil {
		return false
	}
	return a.StartByte() == b.StartByte() && a.EndByte() == b.EndByte() && a.Type() == b.Type()
}

func filcSanitize(s string) string {
	s = strings.ReplaceAll(s, "\t", " ")
	s = strings.ReplaceAll(s, "\r", " ")
	s = strings.ReplaceAll(s, "\n", " ")
	return strings.Join(strings.Fields(s), " ")
}

func filcCompactType(s string) string {
	return strings.Join(strings.Fields(s), "")
}

func filcStripQualifiers(t string) string {
	for {
		changed := false
		for _, p := range []string{"const", "volatile", "std::", "::"} {
			if strings.HasPrefix(t, p) {
				t = t[len(p):]
				changed = true
			}
		}
		for _, suf := range []string{"const", "volatile"} {
			if strings.HasSuffix(t, suf) && len(t) > len(suf) {
				t = t[:len(t)-len(suf)]
				changed = true
			}
		}
		if !changed {
			return t
		}
	}
}

func filcIsIntPtrTypeText(s string) bool {
	return filcIntPtrTypes[filcStripQualifiers(filcCompactType(s))]
}

func filcIsPointerTypeText(s string) bool {
	t := filcCompactType(s)
	if !strings.Contains(t, "*") {
		return false
	}
	if strings.Contains(t, "(*") || strings.Contains(t, "[") || strings.Contains(t, "&") || strings.Contains(t, "operator") {
		return false
	}
	return true
}

func filcLooksIntegerText(s string) bool {
	return filcIntegerTypeRe.MatchString(s)
}

// filcAtomicInner returns the inner type text for std::atomic<...>,
// QAtomicInteger<...>, QBasicAtomicInteger<...>.
func filcAtomicInner(s string) (string, bool) {
	t := filcCompactType(s)
	lt := strings.LastIndex(t, "<")
	gt := strings.LastIndex(t, ">")
	if lt < 0 || gt <= lt {
		return "", false
	}
	prefix := t[:lt]
	if !strings.Contains(prefix, "atomic") && !strings.Contains(prefix, "Atomic") {
		return "", false
	}
	return filcStripQualifiers(t[lt+1 : gt]), true
}

func filcClassifyPrefix(prefix string) (filcTypeClass, bool, string) {
	typeText := filcCompactType(prefix)
	if inner, ok := filcAtomicInner(prefix); ok {
		switch {
		case filcIntPtrTypes[inner]:
			return filcClassIntPtr, true, typeText
		case filcIsPointerTypeText(inner):
			return filcClassPointer, true, typeText
		case filcLooksIntegerText(inner):
			return filcClassInteger, true, typeText
		default:
			return filcClassOther, true, typeText
		}
	}
	if filcIsIntPtrTypeText(prefix) {
		return filcClassIntPtr, false, typeText
	}
	if filcLooksIntegerText(prefix) {
		return filcClassInteger, false, typeText
	}
	return filcClassOther, false, typeText
}

func filcIsDeclaratorKind(t string) bool {
	switch t {
	case "identifier", "field_identifier", "init_declarator", "pointer_declarator",
		"array_declarator", "reference_declarator", "function_declarator",
		"parenthesized_declarator":
		return true
	}
	return false
}

func filcIsTypeSpecifierKind(t string) bool {
	switch t {
	case "primitive_type", "type_identifier", "qualified_identifier",
		"sized_type_specifier", "struct_specifier", "class_specifier",
		"enum_specifier", "template_type", "decltype":
		return true
	}
	return false
}

func filcIsTypeQualifierKind(t string) bool {
	return t == "type_qualifier" || t == "storage_class_specifier"
}

// filcDeclaratorInfo returns the names declared by a declarator, whether it
// declares a pointer, and whether it declares a function.
func filcDeclaratorInfo(n *sitter.Node, src []byte) (names []string, isPtr bool, isFunc bool) {
	if n == nil {
		return nil, false, false
	}
	switch n.Type() {
	case "identifier", "field_identifier":
		return []string{filcNodeText(n, src)}, false, false
	case "init_declarator":
		if n.NamedChildCount() > 0 {
			return filcDeclaratorInfo(n.NamedChild(0), src)
		}
	case "pointer_declarator":
		if n.NamedChildCount() > 0 {
			for i := int(n.NamedChildCount()) - 1; i >= 0; i-- {
				c := n.NamedChild(i)
				if filcIsDeclaratorKind(c.Type()) {
					names, _, isFunc := filcDeclaratorInfo(c, src)
					return names, true, isFunc
				}
			}
		}
	case "reference_declarator":
		for i := 0; i < int(n.NamedChildCount()); i++ {
			c := n.NamedChild(i)
			if filcIsDeclaratorKind(c.Type()) {
				return filcDeclaratorInfo(c, src)
			}
		}
	case "array_declarator":
		if n.NamedChildCount() > 0 {
			c := n.NamedChild(0)
			if filcIsDeclaratorKind(c.Type()) {
				return filcDeclaratorInfo(c, src)
			}
		}
	case "parenthesized_declarator":
		for i := 0; i < int(n.NamedChildCount()); i++ {
			c := n.NamedChild(i)
			if filcIsDeclaratorKind(c.Type()) {
				names, p, f := filcDeclaratorInfo(c, src)
				if len(names) > 0 {
					return names, p, f
				}
			}
		}
	case "function_declarator":
		for i := 0; i < int(n.NamedChildCount()); i++ {
			c := n.NamedChild(i)
			if c.Type() == "parameter_list" {
				continue
			}
			if filcIsDeclaratorKind(c.Type()) {
				names, p, _ := filcDeclaratorInfo(c, src)
				return names, p, true
			}
		}
	case "qualified_identifier":
		if n.NamedChildCount() > 0 {
			c := n.NamedChild(int(n.NamedChildCount()) - 1)
			if c.Type() == "identifier" || c.Type() == "type_identifier" {
				return []string{filcNodeText(c, src)}, false, false
			}
		}
	}
	return nil, false, false
}

func filcDeclaratorHasArray(n *sitter.Node) bool {
	if n == nil {
		return false
	}
	switch n.Type() {
	case "array_declarator":
		return true
	case "init_declarator", "pointer_declarator", "reference_declarator",
		"function_declarator", "parenthesized_declarator":
		for i := 0; i < int(n.NamedChildCount()); i++ {
			c := n.NamedChild(i)
			if filcIsDeclaratorKind(c.Type()) && filcDeclaratorHasArray(c) {
				return true
			}
		}
	}
	return false
}

func filcDeclaratorNameText(n *sitter.Node, src []byte) string {
	names, _, _ := filcDeclaratorInfo(n, src)
	if len(names) == 0 {
		return "-"
	}
	if len(names) > 1 {
		return strings.Join(names, ",")
	}
	return names[0]
}

func (s *filcScanner) nearestScope(n *sitter.Node) *sitter.Node {
	for p := n.Parent(); p != nil; p = p.Parent() {
		if p.Type() == "function_definition" || p.Type() == "lambda_expression" {
			return p
		}
	}
	return nil
}

func (s *filcScanner) tableForScope(n, scope *sitter.Node) map[string]filcDeclInfo {
	if n.Type() == "field_declaration" || scope == nil {
		return s.fileScope
	}
	k := scope.StartByte()
	t := s.scopes[k]
	if t == nil {
		t = map[string]filcDeclInfo{}
		s.scopes[k] = t
	}
	return t
}

func (s *filcScanner) addDecl(table map[string]filcDeclInfo, name string, info filcDeclInfo) {
	if name == "" || name == "operator" || name == "new" || name == "delete" {
		return
	}
	if old, ok := table[name]; ok {
		if old.cls != info.cls {
			old.ambiguous = true
		}
		old.field = old.field || info.field
		table[name] = old
		return
	}
	table[name] = info
}

func (s *filcScanner) collectDecls(n, scope *sitter.Node) {
	if n == nil {
		return
	}
	if n.Type() == "function_definition" || n.Type() == "lambda_expression" {
		scope = n
	}
	switch n.Type() {
	case "declaration", "field_declaration":
		s.processDecl(n, scope)
	case "parameter_declaration", "optional_parameter_declaration":
		if scope != nil {
			s.processDecl(n, scope)
		}
	}
	for i := 0; i < int(n.NamedChildCount()); i++ {
		s.collectDecls(n.NamedChild(i), scope)
	}
}

func (s *filcScanner) processDecl(n, scope *sitter.Node) {
	var declNodes []*sitter.Node
	firstStart := uint32(0)
	haveFirst := false
	for i := 0; i < int(n.NamedChildCount()); i++ {
		c := n.NamedChild(i)
		if !filcIsDeclaratorKind(c.Type()) {
			continue
		}
		declNodes = append(declNodes, c)
		if !haveFirst || c.StartByte() < firstStart {
			firstStart = c.StartByte()
			haveFirst = true
		}
	}
	if len(declNodes) == 0 || !haveFirst || firstStart < n.StartByte() {
		return
	}
	prefix := string(s.src[n.StartByte():firstStart])
	baseCls, atomic, typeText := filcClassifyPrefix(prefix)
	table := s.tableForScope(n, scope)
	for _, d := range declNodes {
		names, isPtr, isFunc := filcDeclaratorInfo(d, s.src)
		if isFunc {
			continue
		}
		for _, name := range names {
			cls := baseCls
			if isPtr {
				cls = filcClassPointer
			}
			if filcDeclaratorHasArray(d) {
				cls = filcClassOther
			}
			s.addDecl(table, name, filcDeclInfo{
				cls:      cls,
				atomic:   atomic,
				field:    n.Type() == "field_declaration",
				typeText: typeText,
			})
		}
	}
}

func (s *filcScanner) lookupDecl(name string, from *sitter.Node) (filcDeclInfo, bool) {
	for p := from; p != nil; p = p.Parent() {
		if p.Type() != "function_definition" && p.Type() != "lambda_expression" {
			continue
		}
		if t := s.scopes[p.StartByte()]; t != nil {
			if d, ok := t[name]; ok {
				return d, true
			}
		}
	}
	d, ok := s.fileScope[name]
	return d, ok
}

func filcParseCastNode(n *sitter.Node, src []byte) (filcCast, bool) {
	if n == nil {
		return filcCast{}, false
	}
	switch n.Type() {
	case "cast_expression":
		if n.NamedChildCount() != 2 {
			return filcCast{}, false
		}
		typ := n.NamedChild(0)
		val := n.NamedChild(1)
		if typ == nil || val == nil || typ.Type() != "type_descriptor" {
			return filcCast{}, false
		}
		return filcCast{node: n, typ: typ, value: val, form: "c"}, true
	case "call_expression":
		if n.NamedChildCount() != 2 {
			return filcCast{}, false
		}
		fn := n.NamedChild(0)
		args := n.NamedChild(1)
		if fn == nil || args == nil || args.Type() != "argument_list" {
			return filcCast{}, false
		}
		if fn.Type() == "template_function" {
			if fn.NamedChildCount() != 2 {
				return filcCast{}, false
			}
			id := fn.NamedChild(0)
			targs := fn.NamedChild(1)
			if id == nil || id.Type() != "identifier" || targs == nil ||
				targs.Type() != "template_argument_list" || targs.NamedChildCount() != 1 ||
				args.NamedChildCount() != 1 {
				return filcCast{}, false
			}
			name := filcNodeText(id, src)
			if name != "static_cast" && name != "reinterpret_cast" {
				return filcCast{}, false
			}
			return filcCast{node: n, typ: targs.NamedChild(0), value: args.NamedChild(0), form: name}, true
		}
		if fn.Type() == "identifier" && args.NamedChildCount() == 1 {
			name := filcNodeText(fn, src)
			if filcIsIntPtrTypeText(name) {
				return filcCast{node: n, typ: fn, value: args.NamedChild(0), form: "functional"}, true
			}
		}
	}
	return filcCast{}, false
}

func filcUnwrapParens(n *sitter.Node) *sitter.Node {
	for n != nil && n.Type() == "parenthesized_expression" && n.NamedChildCount() == 1 {
		n = n.NamedChild(0)
	}
	return n
}

func (s *filcScanner) originOf(v *sitter.Node) (string, string) {
	v = filcUnwrapParens(v)
	if v == nil {
		return "unknown", "uncertain"
	}
	switch v.Type() {
	case "this":
		return "pointer", "certain"
	case "null", "true", "false":
		return "null", "certain"
	case "number_literal":
		t := strings.ToLower(strings.TrimSpace(filcNodeText(v, s.src)))
		trimmed := strings.TrimRight(t, "ul")
		if trimmed == "0" || trimmed == "0x0" || trimmed == "0b0" || trimmed == "0x00" {
			return "null", "certain"
		}
		return "integer", "certain"
	case "identifier":
		t := filcNodeText(v, s.src)
		if t == "this" {
			return "pointer", "certain"
		}
		if d, ok := s.lookupDecl(t, v); ok {
			if d.ambiguous {
				return "unknown", "uncertain"
			}
			switch d.cls {
			case filcClassPointer:
				return "pointer", "certain"
			case filcClassIntPtr, filcClassInteger:
				return "integer", "certain"
			case filcClassOther:
				return "other", "certain"
			}
		}
		return "unknown", "uncertain"
	case "pointer_expression":
		t := strings.TrimSpace(filcNodeText(v, s.src))
		if strings.HasPrefix(t, "&") {
			return "pointer", "likely"
		}
		return "unknown", "uncertain"
	case "unary_expression":
		t := strings.TrimSpace(filcNodeText(v, s.src))
		switch {
		case strings.HasPrefix(t, "&"):
			return "pointer", "likely"
		case strings.HasPrefix(t, "!"), strings.HasPrefix(t, "~"):
			return "integer", "likely"
		}
		return "unknown", "uncertain"
	case "field_expression":
		for _, field := range []string{"field", "argument"} {
			if m := v.ChildByFieldName(field); m != nil && (m.Type() == "identifier" || m.Type() == "field_identifier") {
				if d, ok := s.lookupDecl(filcNodeText(m, s.src), v); ok && !d.ambiguous {
					switch d.cls {
					case filcClassPointer:
						return "pointer", "likely"
					case filcClassIntPtr, filcClassInteger:
						return "integer", "likely"
					case filcClassOther:
						return "other", "likely"
					}
				}
			}
		}
		return "unknown", "uncertain"
	case "cast_expression", "call_expression":
		if cast, ok := filcParseCastNode(v, s.src); ok {
			typ := filcNodeText(cast.typ, s.src)
			if filcIsPointerTypeText(typ) {
				return "pointer", "certain"
			}
			if filcIsIntPtrTypeText(typ) || filcLooksIntegerText(typ) {
				return "integer", "certain"
			}
		}
		if v.Type() == "call_expression" {
			if fn := v.NamedChild(0); fn != nil {
				name := filcNodeText(fn, s.src)
				switch name {
				case "malloc", "calloc", "realloc", "memchr", "getenv", "strerror", "dlsym", "dlopen":
					return "pointer", "likely"
				}
			}
		}
		return "unknown", "uncertain"
	case "new_expression":
		return "pointer", "certain"
	case "string_literal":
		return "pointer", "likely"
	case "binary_expression":
		if v.NamedChildCount() >= 2 {
			left := v.NamedChild(0)
			right := v.NamedChild(1)
			lo, _ := s.originOf(left)
			ro, _ := s.originOf(right)
			op := ""
			if left.EndByte() <= right.StartByte() {
				op = strings.TrimSpace(string(s.src[left.EndByte():right.StartByte()]))
			}
			if lo == "pointer" || ro == "pointer" {
				switch op {
				case "+", "-", "|", "&":
					return "pointer", "likely"
				}
				return "unknown", "uncertain"
			}
			if lo == "integer" && ro == "integer" {
				return "integer", "likely"
			}
			switch op {
			case "|", "&", "^", "<<", ">>", "*", "/", "%":
				// Bitwise/arithmetic operations cannot take a pointer
				// operand directly, so one integer side is enough.
				if lo == "integer" || ro == "integer" {
					return "integer", "likely"
				}
			}
			// One integer operand and one unknown is often pointer
			// arithmetic on a call/member expression; stay uncertain.
			return "unknown", "uncertain"
		}
		return "unknown", "uncertain"
	}
	return "unknown", "uncertain"
}

func (s *filcScanner) castContext(n *sitter.Node) (string, string) {
	top := n
	for {
		p := top.Parent()
		if p != nil && p.Type() == "parenthesized_expression" && p.NamedChildCount() == 1 &&
			filcSameNode(p.NamedChild(0), top) {
			top = p
			continue
		}
		break
	}
	p := top.Parent()
	if p == nil {
		return "other", "-"
	}
	switch p.Type() {
	case "init_declarator":
		if p.NamedChildCount() >= 2 && filcSameNode(p.NamedChild(1), top) {
			name := filcDeclaratorNameText(p.NamedChild(0), s.src)
			pp := p.Parent()
			if pp != nil && pp.Type() == "field_declaration" {
				return "field-init", name
			}
			if pp != nil && pp.Type() == "declaration" && s.nearestScope(pp) == nil {
				return "global-init", name
			}
			return "local-init", name
		}
		return "other", "-"
	case "assignment_expression":
		if p.NamedChildCount() >= 2 && filcSameNode(p.NamedChild(1), top) {
			lhs := p.NamedChild(0)
			lhsText := filcSanitize(filcNodeText(lhs, s.src))
			switch {
			case strings.HasPrefix(lhsText, "*"):
				return "deref-assign", lhsText
			case strings.Contains(lhsText, "->"), strings.Contains(lhsText, "."):
				return "field-assign", lhsText
			default:
				return "local-assign", lhsText
			}
		}
		return "other", "-"
	case "argument_list":
		pp := p.Parent()
		if pp != nil && pp.Type() == "call_expression" {
			return "argument", filcSanitize(filcNodeText(pp.NamedChild(0), s.src))
		}
		if pp != nil && pp.Type() == "new_expression" {
			return "argument", "new"
		}
		return "argument", "-"
	case "return_statement":
		return "return", "-"
	case "field_initializer":
		name := p.ChildByFieldName("name")
		if name == nil && p.NamedChildCount() > 0 {
			name = p.NamedChild(0)
		}
		return "member-init", filcSanitize(filcNodeText(name, s.src))
	case "binary_expression", "unary_expression", "conditional_expression",
		"subscript_expression", "sizeof_expression", "fold_expression":
		return "expression", p.Type()
	case "initializer_list":
		return "initializer-list", "-"
	}
	return "other", p.Type()
}

func (s *filcScanner) addSite(n *sitter.Node, kind, detail string) {
	if n == nil {
		return
	}
	s.sites = append(s.sites, FilcSite{
		File:   s.file,
		Line:   int(n.StartPoint().Row) + 1,
		Col:    int(n.StartPoint().Column) + 1,
		Kind:   kind,
		Detail: filcSanitize(detail),
	})
}

func (s *filcScanner) reportCast(n *sitter.Node, cast filcCast) {
	typText := filcNodeText(cast.typ, s.src)
	srcExpr := filcSanitize(filcNodeText(cast.value, s.src))
	origin, conf := s.originOf(cast.value)
	ctx, target := s.castContext(cast.node)
	target = filcSanitize(target)
	if target == "" {
		target = "-"
	}
	via := "-"
	sourceKind := "expression"
	if v := filcUnwrapParens(cast.value); v != nil && v.Type() == "identifier" {
		via = filcNodeText(v, s.src)
		if d, ok := s.lookupDecl(via, v); ok {
			switch {
			case d.ambiguous:
				sourceKind = "ambiguous"
			case d.field:
				sourceKind = "field"
			default:
				sourceKind = "local"
			}
		} else {
			sourceKind = "unknown-name"
		}
	}
	switch {
	case filcIsIntPtrTypeText(typText):
		// A cast of a plain integer/null/known-class value is not a
		// pointer->integer flow.
		if origin == "integer" || origin == "null" || origin == "other" {
			return
		}
		detail := fmt.Sprintf("form=%s type=%s expr=%q context=%s target=%s source=%q source_kind=%s via=%s origin=%s confidence=%s",
			cast.form, filcCompactType(typText), srcExpr, ctx, target, srcExpr, sourceKind, via, origin, conf)
		s.addSite(cast.node, filcKindPtrToInt, detail)
	case filcIsPointerTypeText(typText):
		// A cast of a pointer/null expression (static_cast/Qt casts) is not an
		// integer->pointer flow.  Keep unknown expressions only when the
		// operand could plausibly hold an integer (identifier, field,
		// subscript); calls and pointer arithmetic are usually pointer casts.
		if origin == "pointer" || origin == "null" || origin == "other" {
			return
		}
		if origin != "integer" {
			v := filcUnwrapParens(cast.value)
			likelyInt := false
			if v != nil {
				switch v.Type() {
				case "identifier", "field_expression", "subscript_expression", "pointer_expression":
					likelyInt = true
				}
			}
			if !likelyInt {
				return
			}
		}
		detail := fmt.Sprintf("form=%s type=%s expr=%q context=%s target=%s source=%q source_kind=%s via=%s origin=%s confidence=%s",
			cast.form, filcCompactType(typText), srcExpr, ctx, target, srcExpr, sourceKind, via, origin, conf)
		s.addSite(cast.node, filcKindIntToPtr, detail)
	}
}

func (s *filcScanner) scanCasts(n *sitter.Node) {
	if n == nil {
		return
	}
	if cast, ok := filcParseCastNode(n, s.src); ok {
		s.reportCast(n, cast)
	}
	for i := 0; i < int(n.NamedChildCount()); i++ {
		s.scanCasts(n.NamedChild(i))
	}
}

func (s *filcScanner) enclosingClass(n *sitter.Node) string {
	for p := n.Parent(); p != nil; p = p.Parent() {
		if p.Type() == "class_specifier" || p.Type() == "struct_specifier" || p.Type() == "union_specifier" {
			if name := p.ChildByFieldName("name"); name != nil {
				return filcSanitize(filcNodeText(name, s.src))
			}
			for i := 0; i < int(p.NamedChildCount()); i++ {
				c := p.NamedChild(i)
				if c.Type() == "type_identifier" {
					return filcSanitize(filcNodeText(c, s.src))
				}
			}
			return "anonymous"
		}
	}
	return "-"
}

func (s *filcScanner) scanFields(n *sitter.Node) {
	if n == nil {
		return
	}
	if n.Type() == "field_declaration" {
		var declNodes []*sitter.Node
		firstStart := uint32(0)
		haveFirst := false
		for i := 0; i < int(n.NamedChildCount()); i++ {
			c := n.NamedChild(i)
			if !filcIsDeclaratorKind(c.Type()) {
				continue
			}
			declNodes = append(declNodes, c)
			if !haveFirst || c.StartByte() < firstStart {
				firstStart = c.StartByte()
				haveFirst = true
			}
		}
		if len(declNodes) > 0 && haveFirst && firstStart >= n.StartByte() {
			prefix := string(s.src[n.StartByte():firstStart])
			cls, atomic, typeText := filcClassifyPrefix(prefix)
			if cls == filcClassIntPtr {
				className := s.enclosingClass(n)
				for _, d := range declNodes {
					names, isPtr, isFunc := filcDeclaratorInfo(d, s.src)
					if isFunc || isPtr || filcDeclaratorHasArray(d) {
						continue
					}
					for _, name := range names {
						detail := fmt.Sprintf("type=%s name=%s atomic=%t class=%s",
							typeText, name, atomic, className)
						s.addSite(d, filcKindTaggedField, detail)
					}
				}
			}
		}
	}
	for i := 0; i < int(n.NamedChildCount()); i++ {
		s.scanFields(n.NamedChild(i))
	}
}

type filcRoundCandidate struct {
	name     string
	nameNode *sitter.Node
	declNode *sitter.Node
	initNode *sitter.Node
}

func (s *filcScanner) scanRoundTrips(n *sitter.Node) {
	if n == nil {
		return
	}
	if n.Type() == "function_definition" {
		s.scanFunctionRoundTrips(n)
	}
	for i := 0; i < int(n.NamedChildCount()); i++ {
		s.scanRoundTrips(n.NamedChild(i))
	}
}

func (s *filcScanner) functionBody(fn *sitter.Node) *sitter.Node {
	for i := 0; i < int(fn.NamedChildCount()); i++ {
		c := fn.NamedChild(i)
		if c.Type() == "compound_statement" {
			return c
		}
	}
	return nil
}

func (s *filcScanner) functionParamNames(fn *sitter.Node) map[string]bool {
	names := map[string]bool{}
	var fdecl *sitter.Node
	var findFD func(*sitter.Node)
	findFD = func(n *sitter.Node) {
		if n == nil || fdecl != nil {
			return
		}
		if n.Type() == "function_declarator" {
			fdecl = n
			return
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			c := n.NamedChild(i)
			if c.Type() == "compound_statement" {
				continue
			}
			findFD(c)
		}
	}
	findFD(fn)
	if fdecl == nil {
		return names
	}
	for i := 0; i < int(fdecl.NamedChildCount()); i++ {
		c := fdecl.NamedChild(i)
		if c.Type() != "parameter_list" {
			continue
		}
		for j := 0; j < int(c.NamedChildCount()); j++ {
			p := c.NamedChild(j)
			if p.Type() != "parameter_declaration" && p.Type() != "optional_parameter_declaration" {
				continue
			}
			for k := 0; k < int(p.NamedChildCount()); k++ {
				ch := p.NamedChild(k)
				if filcIsDeclaratorKind(ch.Type()) {
					ns, _, _ := filcDeclaratorInfo(ch, s.src)
					for _, nm := range ns {
						names[nm] = true
					}
					break
				}
			}
		}
	}
	return names
}

// collectBodyNames counts declarations and candidate int-pointer locals in a
// function body.  Lambda bodies are included so shadowing is detected
// conservatively.
func (s *filcScanner) collectBodyNames(body *sitter.Node) (map[string]int, []filcRoundCandidate) {
	declCount := map[string]int{}
	var cands []filcRoundCandidate
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "declaration" {
			var typeNodes, declNodes []*sitter.Node
			bad := false
			for i := 0; i < int(n.NamedChildCount()); i++ {
				ch := n.NamedChild(i)
				switch {
				case filcIsTypeQualifierKind(ch.Type()):
					bad = true
				case filcIsTypeSpecifierKind(ch.Type()):
					typeNodes = append(typeNodes, ch)
				case filcIsDeclaratorKind(ch.Type()):
					declNodes = append(declNodes, ch)
				default:
					bad = true
				}
			}
			for _, d := range declNodes {
				ns, _, isFunc := filcDeclaratorInfo(d, s.src)
				if isFunc {
					continue
				}
				for _, nm := range ns {
					declCount[nm]++
				}
			}
			if !bad && len(typeNodes) == 1 && len(declNodes) == 1 {
				typeText := filcNodeText(typeNodes[0], s.src)
				_, atomic := filcAtomicInner(typeText)
				if filcIsIntPtrTypeText(typeText) && !atomic {
					d := declNodes[0]
					var nameNode, initNode *sitter.Node
					switch d.Type() {
					case "identifier":
						nameNode = d
					case "init_declarator":
						if d.NamedChildCount() >= 2 && d.NamedChild(0).Type() == "identifier" {
							nameNode = d.NamedChild(0)
							initNode = d.NamedChild(1)
						}
					}
					if nameNode != nil {
						cands = append(cands, filcRoundCandidate{
							name:     filcNodeText(nameNode, s.src),
							nameNode: nameNode,
							declNode: n,
							initNode: initNode,
						})
					}
				}
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(body)
	return declCount, cands
}

func (s *filcScanner) collectIdentUses(body *sitter.Node, name string) []*sitter.Node {
	var uses []*sitter.Node
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "identifier" && filcNodeText(n, s.src) == name {
			uses = append(uses, n)
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(body)
	return uses
}

// classifyRoundUse returns "decl", "ptr-cast", "ptr-write", or "other".
func (s *filcScanner) classifyRoundUse(u, nameNode *sitter.Node) (string, *sitter.Node) {
	if filcSameNode(u, nameNode) {
		return "decl", nil
	}
	top := u
	for {
		p := top.Parent()
		if p != nil && p.Type() == "parenthesized_expression" && p.NamedChildCount() == 1 &&
			filcSameNode(p.NamedChild(0), top) {
			top = p
			continue
		}
		break
	}
	p := top.Parent()
	if p == nil {
		return "other", nil
	}
	switch p.Type() {
	case "cast_expression":
		if cast, ok := filcParseCastNode(p, s.src); ok && filcSameNode(cast.value, top) {
			if filcIsPointerTypeText(filcNodeText(cast.typ, s.src)) {
				return "ptr-cast", p
			}
			return "other", p
		}
	case "argument_list":
		pp := p.Parent()
		if pp != nil && pp.Type() == "call_expression" {
			if cast, ok := filcParseCastNode(pp, s.src); ok && filcSameNode(cast.value, top) {
				if filcIsPointerTypeText(filcNodeText(cast.typ, s.src)) {
					return "ptr-cast", pp
				}
				return "other", pp
			}
		}
	case "assignment_expression":
		if p.NamedChildCount() >= 2 && filcSameNode(p.NamedChild(0), top) {
			op := ""
			if p.NamedChild(0).EndByte() <= p.NamedChild(1).StartByte() {
				op = strings.TrimSpace(string(s.src[p.NamedChild(0).EndByte():p.NamedChild(1).StartByte()]))
			}
			if op != "=" {
				return "other", p
			}
			rhs := filcUnwrapParens(p.NamedChild(1))
			if cast, ok := filcParseCastNode(rhs, s.src); ok && filcIsIntPtrTypeText(filcNodeText(cast.typ, s.src)) {
				if origin, _ := s.originOf(cast.value); origin == "pointer" {
					return "ptr-write", p
				}
			}
			return "other", p
		}
	}
	return "other", p
}

func (s *filcScanner) scanFunctionRoundTrips(fn *sitter.Node) {
	body := s.functionBody(fn)
	if body == nil {
		return
	}
	paramNames := s.functionParamNames(fn)
	declCount, cands := s.collectBodyNames(body)
	for _, c := range cands {
		if c.name == "" || paramNames[c.name] || declCount[c.name] != 1 {
			continue
		}
		initText := "-"
		initOK := false
		if c.initNode != nil {
			initText = filcSanitize(filcNodeText(c.initNode, s.src))
			cast, ok := filcParseCastNode(filcUnwrapParens(c.initNode), s.src)
			if !ok || !filcIsIntPtrTypeText(filcNodeText(cast.typ, s.src)) {
				continue
			}
			if origin, _ := s.originOf(cast.value); origin != "pointer" {
				continue
			}
			initOK = true
		}
		uses := s.collectIdentUses(body, c.name)
		reads, writes, others := 0, 0, 0
		for _, u := range uses {
			// Skip field names in `x.field` / `x->field`.
			if p := u.Parent(); p != nil && p.Type() == "field_expression" {
				if fld := p.ChildByFieldName("field"); fld != nil && filcSameNode(fld, u) {
					continue
				}
				if p.NamedChildCount() >= 2 && filcSameNode(p.NamedChild(1), u) {
					continue
				}
			}
			kind, _ := s.classifyRoundUse(u, c.nameNode)
			switch kind {
			case "decl":
			case "ptr-cast":
				reads++
			case "ptr-write":
				writes++
			default:
				others++
			}
		}
		if initOK {
			writes++
		}
		if others != 0 || reads == 0 || writes == 0 {
			continue
		}
		detail := fmt.Sprintf("var=%s init=%q reads=%d writes=%d", c.name, initText, reads, writes)
		s.addSite(c.declNode, filcKindLocalRoundTrip, detail)
	}
}

// FilcScanFile parses src as C++ and returns the Fil-C unsafe-idiom sites.
// path is used only to fill FilcSite.File.  Syntax errors return an error.
func FilcScanFile(path, src string) ([]FilcSite, error) {
	return filcScanParsed(path, src, true)
}

// FilcScanFileTolerant scans a tree-sitter partial parse despite syntax
// errors (for raw Qt headers that use macros).  It is less precise because
// ERROR nodes can swallow declarations.
func FilcScanFileTolerant(path, src string) ([]FilcSite, error) {
	return filcScanParsed(path, src, false)
}

// ---------------------------------------------------------------------------
// Semantic round-trip patterns (direct expression, alignment, function
// boundary).  These mirror the pattern names in
// harness/filc_pointer_roundtrip_scan.py so a row says what kind of
// pointer -> integer -> pointer flow it is, not just which cast occurred.

func (s *filcScanner) isPointerOrigin(v *sitter.Node) bool {
	origin, _ := s.originOf(v)
	return origin == "pointer"
}

// filcIntCastFeedsPointerCast checks whether ic's integer value flows into
// pc through only parentheses, unary operators and binary arithmetic/mask
// operators.  It returns whether that path exists and whether the integer
// stage does alignment math: an add or subtract plus a mask (or `~`).  A
// plain tag OR such as `quintptr(p) | 1` is not alignment math; like the
// Python scanner it stays a direct-expr-roundtrip.
func filcIntCastFeedsPointerCast(ic *sitter.Node, pc filcCast, src []byte) (bool, bool) {
	node := ic
	hasAddSub := false
	hasMask := false
	for {
		p := node.Parent()
		if p == nil {
			return false, false
		}
		if filcSameNode(p, pc.node) {
			if filcSameNode(node, pc.value) {
				return true, hasAddSub && hasMask
			}
			if node.Type() == "argument_list" && node.NamedChildCount() == 1 &&
				filcSameNode(node.NamedChild(0), pc.value) {
				return true, hasAddSub && hasMask
			}
			return false, false
		}
		switch p.Type() {
		case "parenthesized_expression":
			if p.NamedChildCount() != 1 || !filcSameNode(p.NamedChild(0), node) {
				return false, false
			}
		case "unary_expression":
			if p.NamedChildCount() < 1 ||
				!filcSameNode(p.NamedChild(int(p.NamedChildCount())-1), node) {
				return false, false
			}
			if node.StartByte() >= p.StartByte() {
				op := strings.TrimSpace(string(src[p.StartByte():node.StartByte()]))
				if op == "~" {
					hasMask = true
				}
			}
		case "binary_expression":
			if p.NamedChildCount() != 2 {
				return false, false
			}
			left, right := p.NamedChild(0), p.NamedChild(1)
			if !filcSameNode(left, node) && !filcSameNode(right, node) {
				return false, false
			}
			if left.EndByte() <= right.StartByte() {
				op := strings.TrimSpace(string(src[left.EndByte():right.StartByte()]))
				switch op {
				case "+", "-":
					hasAddSub = true
				case "&":
					hasMask = true
				}
			}
		case "argument_list":
			// Functional cast / reinterpret_cast argument wrapper: the
			// enclosing call must be the pointer cast itself.
			if p.NamedChildCount() != 1 || p.Parent() == nil ||
				!filcSameNode(p.NamedChild(0), node) {
				return false, false
			}
		default:
			return false, false
		}
		node = p
	}
}

// scanDirectRoundTrips reports pointer -> pointer-sized integer -> pointer
// flows inside one expression (not the simple `uintptr_t local` shape that
// local-roundtrip covers).
func (s *filcScanner) scanDirectRoundTrips(n *sitter.Node) {
	if n == nil {
		return
	}
	if pc, ok := filcParseCastNode(n, s.src); ok {
		if filcIsPointerTypeText(nodeText(pc.typ, s.src)) {
			var intCasts []filcCast
			var findIntCasts func(*sitter.Node)
			findIntCasts = func(x *sitter.Node) {
				if x == nil {
					return
				}
				if ic, ok := filcParseCastNode(x, s.src); ok &&
					filcIsIntPtrTypeText(nodeText(ic.typ, s.src)) &&
					s.isPointerOrigin(ic.value) {
					intCasts = append(intCasts, ic)
				}
				for i := 0; i < int(x.NamedChildCount()); i++ {
					findIntCasts(x.NamedChild(i))
				}
			}
			findIntCasts(pc.value)
			for _, ic := range intCasts {
				okPath, hasMath := filcIntCastFeedsPointerCast(ic.node, pc, s.src)
				if !okPath {
					continue
				}
				kind := filcKindDirectExprRoundTrip
				if hasMath {
					kind = filcKindAlignmentRoundTrip
				}
				srcExpr := filcSanitize(filcNodeText(ic.value, s.src))
				sourceKind := "expression"
				via := "-"
				if v := filcUnwrapParens(ic.value); v != nil && v.Type() == "identifier" {
					via = filcNodeText(v, s.src)
					if d, ok := s.lookupDecl(via, v); ok {
						switch {
						case d.ambiguous:
							sourceKind = "ambiguous"
						case d.field:
							sourceKind = "field"
						default:
							sourceKind = "local"
						}
					} else {
						sourceKind = "unknown-name"
					}
				}
				ctx, target := s.castContext(pc.node)
				target = filcSanitize(target)
				if target == "" {
					target = "-"
				}
				detail := fmt.Sprintf("form=%s type=%s expr=%q context=%s target=%s source=%q source_kind=%s via=%s origin=pointer confidence=certain math=%t",
					pc.form, filcCompactType(nodeText(pc.typ, s.src)),
					filcSanitize(filcNodeText(pc.node, s.src)), ctx, target,
					srcExpr, sourceKind, via, hasMath)
				s.addSite(pc.node, kind, detail)
			}
		}
	}
	for i := 0; i < int(n.NamedChildCount()); i++ {
		s.scanDirectRoundTrips(n.NamedChild(i))
	}
}

// filcFunctionDefName returns the declared function name of fn, if readable.
func filcFunctionDefName(fn *sitter.Node, src []byte) string {
	var fdecl *sitter.Node
	for i := 0; i < int(fn.NamedChildCount()); i++ {
		c := fn.NamedChild(i)
		if c.Type() == "function_declarator" {
			fdecl = c
			break
		}
	}
	if fdecl == nil {
		return ""
	}
	for i := 0; i < int(fdecl.NamedChildCount()); i++ {
		c := fdecl.NamedChild(i)
		if c.Type() == "parameter_list" {
			continue
		}
		if filcIsDeclaratorKind(c.Type()) {
			names, _, isFunc := filcDeclaratorInfo(c, src)
			if isFunc {
				continue
			}
			if len(names) > 0 {
				return names[0]
			}
		}
	}
	return ""
}

// filcFunctionReturnsIntPtr reports whether the declared return type of fn
// is a pointer-sized integer type.
func filcFunctionReturnsIntPtr(fn *sitter.Node, src []byte) bool {
	var fdecl *sitter.Node
	for i := 0; i < int(fn.NamedChildCount()); i++ {
		c := fn.NamedChild(i)
		if c.Type() == "function_declarator" {
			fdecl = c
			break
		}
	}
	if fdecl == nil || fdecl.StartByte() <= fn.StartByte() {
		return false
	}
	typeText := string(src[fn.StartByte():fdecl.StartByte()])
	for _, w := range strings.FieldsFunc(typeText, func(r rune) bool {
		return !(r == '_' || r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9')
	}) {
		if filcIsIntPtrTypeText(w) {
			return true
		}
	}
	return false
}

func filcFunctionBody(fn *sitter.Node) *sitter.Node {
	for i := 0; i < int(fn.NamedChildCount()); i++ {
		c := fn.NamedChild(i)
		if c.Type() == "compound_statement" {
			return c
		}
	}
	return nil
}

// filcCollectReturnIntCasts finds `return (uintptr_t)p;` / `return
// quintptr(p);` cast nodes in fn's own body (nested functions/lambdas are
// skipped).
func (s *filcScanner) filcCollectReturnIntCasts(fn *sitter.Node) []filcCast {
	body := filcFunctionBody(fn)
	if body == nil {
		return nil
	}
	var out []filcCast
	var walk func(*sitter.Node)
	walk = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n != body && (n.Type() == "function_definition" || n.Type() == "lambda_expression") {
			return
		}
		if n.Type() == "return_statement" && n.NamedChildCount() > 0 {
			expr := filcUnwrapParens(n.NamedChild(0))
			if ic, ok := filcParseCastNode(expr, s.src); ok &&
				filcIsIntPtrTypeText(nodeText(ic.typ, s.src)) &&
				s.isPointerOrigin(ic.value) {
				out = append(out, ic)
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walk(n.NamedChild(i))
		}
	}
	walk(body)
	return out
}

// filcEnclosingPointerCast returns the pointer cast around n (through
// parentheses), or false when n is not directly cast to a pointer type.
func filcEnclosingPointerCast(n *sitter.Node, src []byte) (filcCast, bool) {
	top := n
	for {
		p := top.Parent()
		if p != nil && p.Type() == "parenthesized_expression" && p.NamedChildCount() == 1 &&
			filcSameNode(p.NamedChild(0), top) {
			top = p
			continue
		}
		break
	}
	p := top.Parent()
	if p == nil {
		return filcCast{}, false
	}
	if p.Type() == "argument_list" && p.NamedChildCount() == 1 && p.Parent() != nil {
		ci, ok := filcParseCastNode(p.Parent(), src)
		if !ok || !filcSameNode(ci.value, p.NamedChild(0)) {
			return filcCast{}, false
		}
		if !filcIsPointerTypeText(nodeText(ci.typ, src)) {
			return filcCast{}, false
		}
		return ci, true
	}
	ci, ok := filcParseCastNode(p, src)
	if !ok || !filcSameNode(ci.value, top) {
		return filcCast{}, false
	}
	if !filcIsPointerTypeText(nodeText(ci.typ, src)) {
		return filcCast{}, false
	}
	return ci, true
}

// scanFunctionBoundaries reports functions that return a pointer cast to a
// pointer-sized integer and call sites that cast that function's result back
// to a pointer (same file only, conservative).
func (s *filcScanner) scanFunctionBoundaries(root *sitter.Node) {
	type funcInfo struct {
		defs    int
		retType bool
		casts   []filcCast
	}
	infos := map[string]*funcInfo{}
	var walkDefs func(*sitter.Node)
	walkDefs = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "function_definition" {
			name := filcFunctionDefName(n, s.src)
			if name != "" {
				info := infos[name]
				if info == nil {
					info = &funcInfo{}
					infos[name] = info
				}
				info.defs++
				if filcFunctionReturnsIntPtr(n, s.src) {
					info.retType = true
					info.casts = append(info.casts, s.filcCollectReturnIntCasts(n)...)
				}
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walkDefs(n.NamedChild(i))
		}
	}
	walkDefs(root)

	tracked := map[string]*funcInfo{}
	for name, info := range infos {
		if info.defs == 1 && info.retType && len(info.casts) > 0 {
			tracked[name] = info
			for _, ic := range info.casts {
				srcExpr := filcSanitize(filcNodeText(ic.value, s.src))
				detail := fmt.Sprintf("form=%s type=%s expr=%q context=return func=%s source=%q origin=pointer confidence=certain",
					ic.form, filcCompactType(nodeText(ic.typ, s.src)),
					filcSanitize(filcNodeText(ic.node, s.src)), name, srcExpr)
				s.addSite(ic.node, filcKindFunctionBoundary, detail)
			}
		}
	}
	if len(tracked) == 0 {
		return
	}

	var walkCalls func(*sitter.Node)
	walkCalls = func(n *sitter.Node) {
		if n == nil {
			return
		}
		if n.Type() == "call_expression" && n.NamedChildCount() == 2 {
			fn := n.NamedChild(0)
			if fn != nil && fn.Type() == "identifier" {
				name := filcNodeText(fn, s.src)
				if _, ok := tracked[name]; ok {
					if pc, ok := filcEnclosingPointerCast(n, s.src); ok {
						ctx, target := s.castContext(pc.node)
						target = filcSanitize(target)
						if target == "" {
							target = "-"
						}
						callText := filcSanitize(filcNodeText(n, s.src))
						detail := fmt.Sprintf("form=%s type=%s expr=%q context=%s target=%s source=%q via=%s func=%s origin=pointer confidence=certain",
							pc.form, filcCompactType(nodeText(pc.typ, s.src)),
							filcSanitize(filcNodeText(pc.node, s.src)), ctx, target,
							callText, name, name)
						s.addSite(pc.node, filcKindFunctionBoundary, detail)
					}
				}
			}
		}
		for i := 0; i < int(n.NamedChildCount()); i++ {
			walkCalls(n.NamedChild(i))
		}
	}
	walkCalls(root)
}

func filcScanParsed(path, src string, strict bool) ([]FilcSite, error) {
	parser := sitter.NewParser()
	parser.SetLanguage(cpp.GetLanguage())
	tree := parser.Parse(nil, []byte(src))
	if tree == nil {
		return nil, fmt.Errorf("filc-scan: tree-sitter parse failed")
	}
	defer tree.Close()
	root := tree.RootNode()
	if strict {
		if err := syntaxCheck(root); err != nil {
			return nil, err
		}
	}
	sc := &filcScanner{
		src:       []byte(src),
		file:      path,
		fileScope: map[string]filcDeclInfo{},
		scopes:    map[uint32]map[string]filcDeclInfo{},
	}
	sc.collectDecls(root, nil)
	sc.scanCasts(root)
	sc.scanFields(root)
	sc.scanRoundTrips(root)
	sc.scanDirectRoundTrips(root)
	sc.scanFunctionBoundaries(root)
	sort.SliceStable(sc.sites, func(i, j int) bool {
		a, b := sc.sites[i], sc.sites[j]
		if a.Line != b.Line {
			return a.Line < b.Line
		}
		if a.Col != b.Col {
			return a.Col < b.Col
		}
		if a.Kind != b.Kind {
			return a.Kind < b.Kind
		}
		return a.Detail < b.Detail
	})
	return sc.sites, nil
}

// FilcScan parses C++ source text without a filename.
func FilcScan(src string) ([]FilcSite, error) {
	return FilcScanFile("", src)
}

// FilcScanPreprocessed expands macros with the C++ compiler, keeps only the
// lines from path (preserving line numbers with blank lines where possible),
// and scans them.
func FilcScanPreprocessed(path, compiler string, flags []string) ([]FilcSite, error) {
	src, err := filcPreprocessPreserveLines(path, compiler, flags)
	if err != nil {
		return nil, err
	}
	return FilcScanFile(path, src)
}

// FilcScanPreprocessedTolerant is FilcScanPreprocessed with tree-sitter error
// recovery, for preprocessed Qt/KDE files that use grammar extensions
// (for example [[deprecated]] attributes inside expanded macros).
func FilcScanPreprocessedTolerant(path, compiler string, flags []string) ([]FilcSite, error) {
	src, err := filcPreprocessPreserveLines(path, compiler, flags)
	if err != nil {
		return nil, err
	}
	return FilcScanFileTolerant(path, src)
}

func filcPreprocessPreserveLines(path, compiler string, flags []string) (string, error) {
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
	target := filepath.Clean(abs)
	var b strings.Builder
	keep := false
	outLines := 0
	markerLine := 0
	seenContent := false
	for _, line := range strings.Split(out.String(), "\n") {
		if strings.HasPrefix(line, "# ") {
			if file, ok := filcMarkerFile(line); ok {
				keep = filepath.Clean(file) == target
				if keep {
					markerLine = filcMarkerLine(line)
					seenContent = false
				}
				continue
			}
		}
		if !keep {
			continue
		}
		if !seenContent && markerLine > 0 {
			for outLines < markerLine-1 {
				b.WriteByte('\n')
				outLines++
			}
			seenContent = true
		}
		b.WriteString(line)
		b.WriteByte('\n')
		outLines++
	}
	return filcBlankStraySemicolonLines(b.String()), nil
}

// filcBlankStraySemicolonLines replaces lines that contain only `;` with an
// empty line.  Preprocessed Qt files (macro expansions plus an extra user
// semicolon) can contain such namespace-scope empty declarations; clang
// accepts them, tree-sitter-cpp reports an ERROR node at top level.
func filcBlankStraySemicolonLines(src string) string {
	lines := strings.Split(src, "\n")
	for i, line := range lines {
		if strings.TrimSpace(line) == ";" {
			lines[i] = ""
		}
	}
	return strings.Join(lines, "\n")
}

// filcMarkerFile returns the quoted filename from a GCC/Clang line marker.
func filcMarkerFile(line string) (string, bool) {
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

// filcMarkerLine returns the target line number from `# 53 "file"`.
func filcMarkerLine(line string) int {
	fields := strings.Fields(line)
	if len(fields) < 3 || fields[0] != "#" {
		return 0
	}
	n, err := strconv.Atoi(fields[1])
	if err != nil || n < 0 {
		return 0
	}
	return n
}

var filcScanExts = map[string]bool{
	".c": true, ".cc": true, ".cpp": true, ".cxx": true,
	".h": true, ".hh": true, ".hpp": true, ".hxx": true,
	".m": true, ".mm": true, ".inl": true,
}

// FilcScanPaths scans files and/or directories.  Directories are walked
// recursively for C/C++ extensions; 3rdparty directories are skipped unless
// include3rdparty is set.  Per-file errors are returned alongside sites so a
// directory scan can continue past unparsable files.
func FilcScanPaths(paths []string, preprocess bool, compiler string, flags []string, include3rdparty bool, tolerant bool) ([]FilcSite, []error) {
	var files []string
	var errs []error
	for _, p := range paths {
		info, err := os.Stat(p)
		if err != nil {
			errs = append(errs, fmt.Errorf("%s: %v", p, err))
			continue
		}
		if !info.IsDir() {
			files = append(files, p)
			continue
		}
		walkErr := filepath.WalkDir(p, func(path string, d fs.DirEntry, err error) error {
			if err != nil {
				errs = append(errs, fmt.Errorf("%s: %v", path, err))
				return nil
			}
			if d.IsDir() {
				if !include3rdparty && d.Name() == "3rdparty" {
					return fs.SkipDir
				}
				return nil
			}
			if filcScanExts[strings.ToLower(filepath.Ext(path))] {
				files = append(files, path)
			}
			return nil
		})
		if walkErr != nil {
			errs = append(errs, fmt.Errorf("%s: %v", p, walkErr))
		}
	}
	sort.Strings(files)
	var sites []FilcSite
	for _, f := range files {
		var s []FilcSite
		var err error
		if preprocess {
			if tolerant {
				s, err = FilcScanPreprocessedTolerant(f, compiler, flags)
			} else {
				s, err = FilcScanPreprocessed(f, compiler, flags)
			}
		} else {
			data, rerr := os.ReadFile(f)
			if rerr != nil {
				err = rerr
			} else if tolerant {
				s, err = FilcScanFileTolerant(f, string(data))
			} else {
				s, err = FilcScanFile(f, string(data))
			}
		}
		if err != nil {
			errs = append(errs, fmt.Errorf("%s: %v", f, err))
			continue
		}
		sites = append(sites, s...)
	}
	return sites, errs
}

// FilcWriteTSV writes sites as tab-separated file, line, kind, detail rows.
func FilcWriteTSV(w io.Writer, sites []FilcSite) error {
	for _, s := range sites {
		if _, err := fmt.Fprintf(w, "%s\t%d\t%s\t%s\n", s.File, s.Line, s.Kind, filcSanitize(s.Detail)); err != nil {
			return err
		}
	}
	return nil
}
