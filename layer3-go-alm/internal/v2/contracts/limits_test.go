package contracts

import (
	"bytes"
	"go/ast"
	"go/parser"
	"go/token"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Every maintained Go package, entrypoint and authored test is covered. The
// explicit unsupported _prototype archive is not a second execution path.
func TestAllMaintainedSourceLimits(t *testing.T) {
	root, err := filepath.Abs("../../..")
	if err != nil {
		t.Fatal(err)
	}
	err = filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.IsDir() && path != root && (strings.HasPrefix(entry.Name(), "_") || strings.HasPrefix(entry.Name(), ".") || entry.Name() == "build") {
			return filepath.SkipDir
		}
		if !entry.IsDir() && strings.HasSuffix(path, ".go") {
			checkSource(t, path)
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
}

func checkSource(t *testing.T, path string) {
	t.Helper()
	source, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if bytes.Count(source, []byte("\n")) > 500 {
		t.Errorf("%s exceeds 500 lines", path)
	}
	positions := token.NewFileSet()
	file, err := parser.ParseFile(positions, path, source, 0)
	if err != nil {
		t.Fatal(err)
	}
	checkDefinitions(t, positions, file)
	ast.Walk(nesting{test: t, positions: positions}, file)
}

func checkDefinitions(t *testing.T, positions *token.FileSet, file *ast.File) {
	ast.Inspect(file, func(node ast.Node) bool {
		switch node.(type) {
		case *ast.FuncDecl, *ast.FuncLit, *ast.StructType, *ast.InterfaceType:
			first, last := positions.Position(node.Pos()), positions.Position(node.End())
			if last.Line-first.Line+1 > 50 {
				t.Errorf("%s:%d definition exceeds 50 lines", first.Filename, first.Line)
			}
		}
		return true
	})
}

type nesting struct {
	test      *testing.T
	positions *token.FileSet
	depth     int
}

func (value nesting) Visit(node ast.Node) ast.Visitor {
	if node == nil {
		return nil
	}
	switch node.(type) {
	case *ast.IfStmt, *ast.ForStmt, *ast.RangeStmt, *ast.SwitchStmt, *ast.TypeSwitchStmt, *ast.SelectStmt:
		value.depth++
	}
	if value.depth > 3 {
		first := value.positions.Position(node.Pos())
		value.test.Errorf("%s:%d control nesting exceeds three levels", first.Filename, first.Line)
	}
	return value
}
