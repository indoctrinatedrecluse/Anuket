//! Completions and snippets.
//!
//! Completions merge language keywords/types, document symbols, identifiers,
//! member completions after `.` and a large snippet catalog covering the
//! supported languages and frameworks. Snippets use editor-standard
//! placeholders (`$1`, `${1:name}`, `$0`); [`snippet_cursor`] expands a snippet
//! into plain text plus the cursor position.

use crate::languages::LanguageDef;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompletionKind {
    Keyword,
    Type,
    Function,
    Method,
    Property,
    Variable,
    Snippet,
    Module,
    Constant,
    Text,
}

impl CompletionKind {
    pub fn label(&self) -> &'static str {
        match self {
            CompletionKind::Keyword => "keyword",
            CompletionKind::Type => "type",
            CompletionKind::Function => "function",
            CompletionKind::Method => "method",
            CompletionKind::Property => "property",
            CompletionKind::Variable => "variable",
            CompletionKind::Snippet => "snippet",
            CompletionKind::Module => "module",
            CompletionKind::Constant => "constant",
            CompletionKind::Text => "text",
        }
    }

    pub fn glyph(&self) -> &'static str {
        match self {
            CompletionKind::Keyword => "kw",
            CompletionKind::Type => "ty",
            CompletionKind::Function => "fn",
            CompletionKind::Method => "m",
            CompletionKind::Property => "p",
            CompletionKind::Variable => "v",
            CompletionKind::Snippet => "sn",
            CompletionKind::Module => "mod",
            CompletionKind::Constant => "c",
            CompletionKind::Text => "t",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub kind: CompletionKind,
    pub insert_text: String,
    pub documentation: Option<String>,
    /// Lower sorts first.
    pub priority: u16,
}

impl CompletionItem {
    fn new(label: &str, detail: &str, kind: CompletionKind, insert_text: &str, priority: u16) -> Self {
        Self {
            label: label.to_string(),
            detail: detail.to_string(),
            kind,
            insert_text: insert_text.to_string(),
            documentation: None,
            priority,
        }
    }

    fn with_doc(mut self, doc: &str) -> Self {
        self.documentation = Some(doc.to_string());
        self
    }
}

struct SnippetDef {
    prefix: &'static str,
    detail: &'static str,
    language: &'static str,
    framework: &'static str,
    body: &'static str,
}

macro_rules! s {
    ($prefix:expr, $detail:expr, $lang:expr, $fw:expr, $body:expr) => {
        SnippetDef {
            prefix: $prefix,
            detail: $detail,
            language: $lang,
            framework: $fw,
            body: $body,
        }
    };
}

static SNIPPETS: &[SnippetDef] = &[
    // ---------------------------------------------------------------- Rust
    s!("fn", "Function", "rust", "", "fn ${1:name}(${2}) ${3:-> ${4:()}} {\n    ${0}\n}"),
    s!("main", "Main function", "rust", "", "fn main() {\n    ${0}\n}"),
    s!("struct", "Struct definition", "rust", "", "struct ${1:Name} {\n    ${2:field}: ${3:Type},\n}"),
    s!("enum", "Enum definition", "rust", "", "enum ${1:Name} {\n    ${2:Variant},\n}"),
    s!("impl", "Impl block", "rust", "", "impl ${1:Type} {\n    ${0}\n}"),
    s!("trait", "Trait definition", "rust", "", "trait ${1:Name} {\n    ${0}\n}"),
    s!("test", "Unit test module", "rust", "", "#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn ${1:name}() {\n        ${0}\n    }\n}"),
    s!("match", "Match expression", "rust", "", "match ${1:value} {\n    ${2:pattern} => ${3:result},\n    _ => ${0:todo!()},\n}"),
    s!("iflet", "if let expression", "rust", "", "if let ${1:Some(x)} = ${2:expr} {\n    ${0}\n}"),
    s!("for", "For loop", "rust", "", "for ${1:item} in ${2:iter} {\n    ${0}\n}"),
    s!("derive", "Derive attributes", "rust", "", "#[derive(Debug, Clone, ${1:PartialEq})]"),
    s!("println", "Println macro", "rust", "", "println!(\"${1:}\"${2:, ${3:args}});"),
    s!("tokio_main", "Tokio async main", "rust", "", "#[tokio::main]\nasync fn main() -> anyhow::Result<()> {\n    ${0}\n    Ok(())\n}"),
    s!("tauri_cmd", "Tauri command", "rust", "tauri", "#[tauri::command]\nfn ${1:command_name}(${2}) -> Result<${3:String}, String> {\n    ${0}\n}"),
    s!("tauri_builder", "Tauri builder setup", "rust", "tauri", "tauri::Builder::default()\n    .invoke_handler(tauri::generate_handler![${1:greet}])\n    .run(tauri::generate_context!())\n    .expect(\"error while running tauri application\");"),
    s!("axum_route", "Axum route handler", "rust", "axum", "async fn ${1:handler}(State(state): State<${2:AppState}>) -> ${3:impl IntoResponse} {\n    ${0}\n}"),
    s!("actix_handler", "Actix Web handler", "rust", "actix_web", "#[get(\"/${1:path}\")]\nasync fn ${2:index}() -> impl Responder {\n    ${0}\n}"),
    // ------------------------------------------------------------------ C
    s!("main", "Main function", "c", "", "int main(int argc, char **argv) {\n    ${0}\n    return 0;\n}"),
    s!("include", "Include header", "c", "", "#include <${1:stdio.h}>"),
    s!("printf", "Printf call", "c", "", "printf(\"${1:%s}\\n\", ${2:value});"),
    s!("struct", "Struct definition", "c", "", "typedef struct ${1:Name} {\n    ${2:int field};\n} ${1:Name};"),
    s!("for", "For loop", "c", "", "for (int ${1:i} = 0; ${1:i} < ${2:n}; ${1:i}++) {\n    ${0}\n}"),
    s!("malloc", "Allocate memory", "c", "", "${1:void} *${2:ptr} = malloc(sizeof(${3:Type}) * ${4:count});"),
    s!("ifndef", "Header guard", "c", "", "#ifndef ${1:HEADER_H}\n#define ${1:HEADER_H}\n\n${0}\n#endif"),
    // ---------------------------------------------------------------- C++
    s!("main", "Main function", "cpp", "", "int main(int argc, char **argv) {\n    ${0}\n    return 0;\n}"),
    s!("class", "Class definition", "cpp", "", "class ${1:Name} {\npublic:\n    ${1:Name}(${2}) = default;\n    ${3:void method();}\n\nprivate:\n    ${0}\n};"),
    s!("struct", "Struct definition", "cpp", "", "struct ${1:Name} {\n    ${2:Type field};\n};"),
    s!("template", "Template declaration", "cpp", "", "template <typename ${1:T}>\n${2:void} ${3:function}(${4:T value}) {\n    ${0}\n}"),
    s!("cout", "Print to stdout", "cpp", "", "std::cout << ${1:value} << std::endl;"),
    s!("vector", "Vector declaration", "cpp", "", "std::vector<${1:int}> ${2:items};"),
    s!("unique_ptr", "Unique pointer", "cpp", "", "auto ${1:ptr} = std::make_unique<${2:Type}>(${3});"),
    s!("lambda", "Lambda expression", "cpp", "", "[]{ ${1} }"),
    s!("forloop", "Range for loop", "cpp", "", "for (const auto &${1:item} : ${2:container}) {\n    ${0}\n}"),
    // ---------------------------------------------------------------- C#
    s!("class", "Class definition", "csharp", "", "public class ${1:Name}\n{\n    ${0}\n}"),
    s!("main", "Main method", "csharp", "", "static void Main(string[] args)\n{\n    ${0}\n}"),
    s!("prop", "Auto property", "csharp", "", "public ${1:string} ${2:Name} { get; set; }"),
    s!("async", "Async method", "csharp", "", "public async Task<${1:void}> ${2:MethodAsync}()\n{\n    ${0}\n}"),
    s!("record", "Record type", "csharp", "", "public record ${1:Name}(${2:string Value});"),
    s!("linq", "LINQ query", "csharp", "", "var ${1:result} = ${2:items}.Where(x => ${3:x != null}).Select(x => ${4:x}).ToList();"),
    s!("foreach", "Foreach loop", "csharp", "", "foreach (var ${1:item} in ${2:items})\n{\n    ${0}\n}"),
    s!("ctrl", "ASP.NET API controller", "csharp", "aspnet", "[ApiController]\n[Route(\"api/[controller]\")]\npublic class ${1:Name}Controller : ControllerBase\n{\n    [HttpGet]\n    public IActionResult Get()\n    {\n        ${0}\n    }\n}"),
    s!("blazor_page", "Blazor page component", "csharp", "blazor", "@page \"/${1:route}\"\n\n<h1>${2:Title}</h1>\n\n${0}"),
    // ---------------------------------------------------------------- Java
    s!("class", "Class definition", "java", "", "public class ${1:Name} {\n    ${0}\n}"),
    s!("psvm", "Public static void main", "java", "", "public static void main(String[] args) {\n    ${0}\n}"),
    s!("method", "Method definition", "java", "", "public ${1:void} ${2:method}(${3}) {\n    ${0}\n}"),
    s!("interface", "Interface definition", "java", "", "public interface ${1:Name} {\n    ${0}\n}"),
    s!("trycatch", "Try/catch block", "java", "", "try {\n    ${1}\n} catch (${2:Exception} e) {\n    ${0:e.printStackTrace();}\n}"),
    s!("stream", "Stream pipeline", "java", "", "${1:items}.stream()\n    .filter(x -> ${2:true})\n    .map(x -> ${3:x})\n    .collect(Collectors.toList());"),
    s!("junit", "JUnit test", "java", "", "@ParameterizedTest\n@ValueSource(strings = {\"${1:value}\"})\nvoid ${2:testName}(String input) {\n    ${0}\n}"),
    s!("rest_controller", "Spring REST controller", "java", "spring_boot", "@RestController\n@RequestMapping(\"/api/${1:resource}\")\npublic class ${2:Name}Controller {\n    @GetMapping\n    public List<${3:Object}> findAll() {\n        ${0}\n    }\n}"),
    // -------------------------------------------------------------- Kotlin
    s!("fun", "Function", "kotlin", "", "fun ${1:name}(${2}): ${3:Unit} {\n    ${0}\n}"),
    s!("data", "Data class", "kotlin", "", "data class ${1:Name}(\n    val ${2:id}: ${3:Long},\n)"),
    s!("main", "Main function", "kotlin", "", "fun main() {\n    ${0}\n}"),
    s!("coroutine", "Suspend function", "kotlin", "", "suspend fun ${1:name}(): ${2:Unit} = coroutineScope {\n    ${0}\n}"),
    s!("when", "When expression", "kotlin", "", "when (${1:value}) {\n    ${2:condition} -> ${3:result}\n    else -> ${0}\n}"),
    // --------------------------------------------------------------- Scala
    s!("object", "Object definition", "scala", "", "object ${1:Name} {\n    ${0}\n}"),
    s!("caseclass", "Case class", "scala", "", "case class ${1:Name}(${2:field}: ${3:String})"),
    s!("def", "Function definition", "scala", "", "def ${1:name}(${2}): ${3:Unit} = {\n    ${0}\n}"),
    // ------------------------------------------------------------------ Go
    s!("main", "Main package", "go", "", "package main\n\nimport \"fmt\"\n\nfunc main() {\n    ${0:fmt.Println(\"hello\")}\n}"),
    s!("func", "Function", "go", "", "func ${1:name}(${2}) ${3:error} {\n    ${0}\n}"),
    s!("struct", "Struct definition", "go", "", "type ${1:Name} struct {\n    ${2:Field} ${3:string}\n}"),
    s!("iferr", "If error check", "go", "", "if err != nil {\n    return ${0:err}\n}"),
    s!("for", "For loop", "go", "", "for ${1:i} := 0; ${1:i} < ${2:n}; ${1:i}++ {\n    ${0}\n}"),
    s!("test", "Test function", "go", "", "func Test${1:Name}(t *testing.T) {\n    ${0}\n}"),
    s!("gin_handler", "Gin handler", "go", "gin", "func ${1:handler}(c *gin.Context) {\n    c.JSON(http.StatusOK, gin.H{\"message\": \"${2:ok}\"})\n}"),
    s!("http_handler", "net/http handler", "go", "", "func ${1:handler}(w http.ResponseWriter, r *http.Request) {\n    ${0}\n}"),
    // -------------------------------------------------------------- Python
    s!("def", "Function definition", "python", "", "def ${1:name}(${2}) -> ${3:None}:\n    ${0}"),
    s!("class", "Class definition", "python", "", "class ${1:Name}:\n    def __init__(self, ${2}) -> None:\n        ${0}"),
    s!("ifmain", "Main guard", "python", "", "if __name__ == \"__main__\":\n    ${0:main()}"),
    s!("for", "For loop", "python", "", "for ${1:item} in ${2:items}:\n    ${0}"),
    s!("try", "Try/except block", "python", "", "try:\n    ${1}\nexcept ${2:Exception} as exc:\n    ${0}"),
    s!("with", "Context manager", "python", "", "with ${1:open(path)} as ${2:handle}:\n    ${0}"),
    s!("dataclass", "Dataclass definition", "python", "", "from dataclasses import dataclass\n\n@dataclass\nclass ${1:Name}:\n    ${2:field}: ${3:str}"),
    s!("async", "Async function", "python", "", "async def ${1:name}(${2}) -> ${3:None}:\n    ${0}"),
    s!("comp", "List comprehension", "python", "", "[${1:expr} for ${2:item} in ${3:items} if ${4:condition}]"),
    s!("pytest", "Pytest test", "python", "", "def test_${1:name}():\n    assert ${2:result} == ${0:expected}"),
    s!("flask_route", "Flask route", "python", "flask", "@app.route(\"/${1:path}\", methods=[\"GET\"])\ndef ${2:index}():\n    return ${0:jsonify({\"ok\": True})}"),
    s!("fastapi_route", "FastAPI route", "python", "fastapi", "@app.get(\"/${1:path}\")\nasync def ${2:endpoint}() -> ${3:dict}:\n    return ${0:{\"ok\": True}}"),
    s!("django_view", "Django view", "python", "django", "def ${1:view}(request):\n    ${2:context} = {}\n    return render(request, \"${3:template}.html\", ${2:context})"),
    s!("django_model", "Django model", "python", "django", "class ${1:Name}(models.Model):\n    ${2:field} = models.CharField(max_length=${3:255})\n\n    def __str__(self) -> str:\n        return ${0:self.name}"),
    // ------------------------------------------------------ JavaScript
    s!("fn", "Function", "javascript", "", "function ${1:name}(${2}) {\n    ${0}\n}"),
    s!("arrow", "Arrow function", "javascript", "", "const ${1:name} = (${2}) => {\n    ${0}\n};"),
    s!("class", "Class definition", "javascript", "", "class ${1:Name} {\n    constructor(${2}) {\n        ${0}\n    }\n}"),
    s!("log", "Console log", "javascript", "", "console.log(${1:value});"),
    s!("import", "Import statement", "javascript", "", "import { ${1:name} } from \"${2:module}\";"),
    s!("export", "Export function", "javascript", "", "export function ${1:name}(${2}) {\n    ${0}\n}"),
    s!("forof", "For..of loop", "javascript", "", "for (const ${1:item} of ${2:items}) {\n    ${0}\n}"),
    s!("async", "Async function", "javascript", "", "async function ${1:name}(${2}) {\n    ${0}\n}"),
    s!("fetch", "Fetch JSON", "javascript", "", "const response = await fetch(\"${1:url}\");\nconst data = await response.json();"),
    s!("promise", "Promise chain", "javascript", "", "Promise.resolve(${1:value})\n    .then((result) => {\n        ${0}\n    })\n    .catch(console.error);"),
    s!("express_route", "Express route", "javascript", "express", "app.${1:get}(\"/${2:path}\", async (req, res) => {\n    ${0:res.json({ ok: true });}\n});"),
    s!("react_component", "React component", "javascript", "react", "export function ${1:Component}(${2:props}) {\n    return (\n        <div>${0}</div>\n    );\n}"),
    s!("react_hook", "React hook import", "javascript", "react", "import { ${1:useState} } from \"react\";"),
    s!("react_state", "useState hook", "javascript", "react", "const [${1:state}, set${2:State}] = useState(${3});"),
    s!("vue_script", "Vue script setup", "javascript", "vue", "<script setup>\nimport { ref } from \"vue\";\n\nconst ${1:count} = ref(${2:0});\n</script>"),
    s!("svelte_script", "Svelte script", "javascript", "svelte", "<script>\n    let ${1:count} = ${2:0};\n</script>"),
    // -------------------------------------------------------- TypeScript
    s!("interface", "Interface definition", "typescript", "", "interface ${1:Name} {\n    ${2:field}: ${3:string};\n}"),
    s!("type", "Type alias", "typescript", "", "type ${1:Name} = ${2:string};"),
    s!("fn", "Typed function", "typescript", "", "function ${1:name}(${2}: ${3:string}): ${4:void} {\n    ${0}\n}"),
    s!("arrow", "Typed arrow function", "typescript", "", "const ${1:name} = (${2}: ${3:string}): ${4:void} => {\n    ${0}\n};"),
    s!("async", "Typed async function", "typescript", "", "async function ${1:name}(${2}): Promise<${3:void}> {\n    ${0}\n}"),
    s!("enum", "Enum definition", "typescript", "", "enum ${1:Name} {\n    ${2:Value} = \"${3:value}\",\n}"),
    s!("class", "Class definition", "typescript", "", "export class ${1:Name} {\n    constructor(private readonly ${2:deps}) {}\n\n    ${0}\n}"),
    s!("react_component", "React TSX component", "typescript", "react", "type ${1:Props} = {\n    ${2:label}: string;\n};\n\nexport function ${3:Component}({ ${2:label} }: ${1:Props}) {\n    return (\n        <div>${2:label}</div>\n    );\n}"),
    s!("react_state", "useState hook", "typescript", "react", "const [${1:state}, set${2:State}] = useState<${3:string}>(${4});"),
    s!("angular_component", "Angular component", "typescript", "angular", "@Component({\n    selector: \"app-${1:name}\",\n    standalone: true,\n    templateUrl: \"./${1:name}.component.html\",\n})\nexport class ${2:Name}Component {\n    ${0}\n}"),
    s!("angular_service", "Angular injectable service", "typescript", "angular", "@Injectable({ providedIn: 'root' })\nexport class ${1:Name}Service {\n    private readonly http = inject(HttpClient);\n\n    ${0}\n}"),
    s!("express_route", "Express route (TS)", "typescript", "express", "app.${1:get}(\"/${2:path}\", async (req: Request, res: Response) => {\n    ${0:res.json({ ok: true });}\n});"),
    s!("vue_script", "Vue script setup (TS)", "typescript", "vue", "<script setup lang=\"ts\">\nimport { ref } from \"vue\";\n\nconst ${1:count} = ref<number>(${2:0});\n</script>"),
    s!("svelte_script", "Svelte script (TS)", "typescript", "svelte", "<script lang=\"ts\">\n    let ${1:count}: number = ${2:0};\n</script>"),
    s!("solid_component", "SolidJS component", "typescript", "solid", "import { createSignal } from \"solid-js\";\n\nexport function ${1:Component}() {\n    const [${2:count}, set${3:Count}] = createSignal(${4:0});\n    return <div>{${2:count}()}</div>;\n}"),
    s!("tauri_invoke", "Tauri invoke call", "typescript", "tauri", "import { invoke } from \"@tauri-apps/api/core\";\n\nconst result = await invoke<${1:string}>(\"${2:command}\", { ${3} });"),
    // ---------------------------------------------------------------- Ruby
    s!("def", "Method definition", "ruby", "", "def ${1:name}(${2})\n  ${0}\nend"),
    s!("class", "Class definition", "ruby", "", "class ${1:Name}\n  def initialize(${2})\n    ${0}\n  end\nend"),
    s!("each", "Each block", "ruby", "", "${1:items}.each do |${2:item}|\n  ${0}\nend"),
    s!("rails_controller", "Rails controller action", "ruby", "rails", "def ${1:index}\n  @${2:items} = ${3:Model}.all\n  render json: @${2:items}\nend"),
    // ----------------------------------------------------------------- PHP
    s!("function", "Function definition", "php", "", "function ${1:name}(${2}): ${3:void} {\n    ${0}\n}"),
    s!("class", "Class definition", "php", "", "class ${1:Name} {\n    public function __construct(private ${2:string} \\$${3:value}) {}\n\n    ${0}\n}"),
    s!("laravel_route", "Laravel route", "php", "laravel", "Route::${1:get}('/${2:path}', [${3:Controller}::class, '${4:index}'])->name('${5:name}');"),
    s!("blade_directive", "Blade foreach", "php", "laravel", "@foreach (\\$${1:items} as \\$${2:item})\n    {{ \\$${2:item} }}\n@endforeach"),
    // ---------------------------------------------------------------- Swift
    s!("func", "Function definition", "swift", "", "func ${1:name}(${2}) -> ${3:Void} {\n    ${0}\n}"),
    s!("struct", "Struct definition", "swift", "", "struct ${1:Name} {\n    let ${2:field}: ${3:String}\n}"),
    s!("guard", "Guard statement", "swift", "", "guard let ${1:value} = ${2:optional} else {\n    return\n}"),
    // ----------------------------------------------------------------- Dart
    s!("main", "Main function", "dart", "", "void main() {\n    runApp(const ${1:MyApp}());\n}"),
    s!("class", "Class definition", "dart", "", "class ${1:Name} {\n    final ${2:String} ${3:value};\n\n    const ${1:Name}({required this.${3:value}});\n}"),
    s!("stateless", "Flutter StatelessWidget", "dart", "flutter", "class ${1:Name} extends StatelessWidget {\n    const ${1:Name}({super.key});\n\n    @override\n    Widget build(BuildContext context) {\n        return ${0:const SizedBox.shrink()};\n    }\n}"),
    s!("stateful", "Flutter StatefulWidget", "dart", "flutter", "class ${1:Name} extends StatefulWidget {\n    const ${1:Name}({super.key});\n\n    @override\n    State<${1:Name}> createState() => _${1:Name}State();\n}\n\nclass _${1:Name}State extends State<${1:Name}> {\n    @override\n    Widget build(BuildContext context) {\n        return ${0:const SizedBox.shrink()};\n    }\n}"),
    // ------------------------------------------------------------------ Lua
    s!("function", "Function definition", "lua", "", "local function ${1:name}(${2})\n    ${0}\nend"),
    s!("for", "Numeric for loop", "lua", "", "for ${1:i} = ${2:1}, ${3:n} do\n    ${0}\nend"),
    // ---------------------------------------------------------------- Shell
    s!("shebang", "Bash shebang", "shell", "", "#!/usr/bin/env bash\nset -euo pipefail\n\n${0}"),
    s!("if", "If statement", "shell", "", "if [[ ${1:condition} ]]; then\n    ${0}\nfi"),
    s!("for", "For loop", "shell", "", "for ${1:item} in ${2:list}; do\n    ${0}\n done"),
    s!("function", "Function definition", "shell", "", "${1:name}() {\n    ${0}\n}"),
    // ----------------------------------------------------------- PowerShell
    s!("function", "Function definition", "powershell", "", "function ${1:Name} {\n    param(${2})\n    ${0}\n}"),
    s!("foreach", "ForEach loop", "powershell", "", "foreach (\\$${1:item} in \\$${2:items}) {\n    ${0}\n}"),
    s!("try", "Try/catch", "powershell", "", "try {\n    ${1}\n} catch {\n    Write-Error \\$_.Exception.Message\n}"),
    // ------------------------------------------------------------------ SQL
    s!("select", "Select query", "sql", "", "SELECT ${1:columns}\nFROM ${2:table}\nWHERE ${3:condition};"),
    s!("insert", "Insert statement", "sql", "", "INSERT INTO ${1:table} (${2:columns})\nVALUES (${3:values});"),
    s!("update", "Update statement", "sql", "", "UPDATE ${1:table}\nSET ${2:column} = ${3:value}\nWHERE ${4:condition};"),
    s!("create_table", "Create table", "sql", "", "CREATE TABLE ${1:table} (\n    id INTEGER PRIMARY KEY,\n    ${2:name} TEXT NOT NULL\n);"),
    s!("join", "Join query", "sql", "", "SELECT *\nFROM ${1:a}\nINNER JOIN ${2:b} ON ${2:b}.${3:a_id} = ${1:a}.id\nWHERE ${4:condition};"),
    // ----------------------------------------------------------------- HTML
    s!("html5", "HTML5 boilerplate", "html", "", "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n    <meta charset=\"UTF-8\" />\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n    <title>${1:Document}</title>\n</head>\n<body>\n    ${0}\n</body>\n</html>"),
    s!("div", "Div element", "html", "", "<div class=\"${1:container}\">\n    ${0}\n</div>"),
    s!("script", "Script tag", "html", "", "<script src=\"${1:app.js}\" defer></script>"),
    s!("form", "Form element", "html", "", "<form action=\"${1:/submit}\" method=\"${2:post}\">\n    ${0}\n</form>"),
    s!("vue_template", "Vue template", "html", "vue", "<template>\n    <div>${0}</div>\n</template>"),
    s!("svelte_each", "Svelte each block", "html", "svelte", "{#each ${1:items} as ${2:item}}\n    <li>${2:item}</li>\n{/each}"),
    // ------------------------------------------------------------------ CSS
    s!("flex", "Flex container", "css", "", "display: flex;\nalign-items: center;\njustify-content: ${1:space-between};\ngap: ${2:8px};"),
    s!("grid", "Grid container", "css", "", "display: grid;\ngrid-template-columns: repeat(${1:3}, minmax(0, 1fr));\ngap: ${2:16px};"),
    s!("media", "Media query", "css", "", "@media (max-width: ${1:768px}) {\n    ${0}\n}"),
    s!("keyframes", "Keyframes", "css", "", "@keyframes ${1:fade} {\n    from { opacity: 0; }\n    to { opacity: 1; }\n}"),
    s!("transition", "Transition", "css", "", "transition: ${1:all} ${2:150ms} ${3:ease};"),
    // ------------------------------------------------------------ Data files
    s!("dockerfile", "Multi-stage Dockerfile", "dockerfile", "", "FROM ${1:rust:1} AS builder\nWORKDIR /app\nCOPY . .\nRUN ${2:cargo build --release}\n\nFROM debian:bookworm-slim\nCOPY --from=builder /app/target/release/${3:app} /usr/local/bin/${3:app}\nCMD [\"${3:app}\"]"),
    s!("compose", "Docker Compose service", "yaml", "", "services:\n  ${1:app}:\n    image: ${2:nginx:alpine}\n    ports:\n      - \"${3:8080}:80\""),
    s!("action", "GitHub Actions job", "yaml", "", "on:\n  push:\n    branches: [${1:main}]\njobs:\n  ${2:build}:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - run: ${0:npm ci && npm test}"),
    s!("proto_message", "Protobuf message", "protobuf", "", "message ${1:Name} {\n    string ${2:field} = 1;\n}"),
    s!("proto_service", "Protobuf service", "protobuf", "", "service ${1:Name} {\n    rpc ${2:Method}(${3:Request}) returns (${4:Response});\n}"),
    s!("graphql_query", "GraphQL query", "graphql", "", "query ${1:Name}(${2:\\$id: ID!}) {\n    ${0:field(id: $id)} {\n        id\n    }\n}"),
    s!("gql_type", "GraphQL type", "graphql", "", "type ${1:Name} {\n    id: ID!\n    ${2:name}: String!\n}"),
    s!("sol_contract", "Solidity contract", "solidity", "", "contract ${1:Name} {\n    ${0}\n}"),
    s!("tf_resource", "Terraform resource", "hcl", "", "resource \"${1:aws_s3_bucket}\" \"${2:name}\" {\n    ${0}\n}"),
    // -------------------------------------------------------------- Markdown
    s!("fence", "Code fence", "markdown", "", "```${1:rust}\n${0}\n```"),
    s!("table", "Markdown table", "markdown", "", "| ${1:Column} | ${2:Value} |\n| --- | --- |\n| ${0} | |"),
    // ---------------------------------------------------------------- Pascal
    s!("program", "Pascal program", "pascal", "", "program ${1:Main};\nbegin\n    ${0:WriteLn('Hello');}\nend."),
    s!("unit", "Pascal unit", "pascal", "", "unit ${1:MyUnit};\n\ninterface\n\n${2}\n\nimplementation\n\n${0}\n\nend."),
    s!("procedure", "Pascal procedure", "pascal", "", "procedure ${1:DoWork}(${2:X: Integer});\nbegin\n    ${0}\nend;"),
    s!("function", "Pascal function", "pascal", "", "function ${1:Compute}(${2:X: Integer}): ${3:Integer};\nbegin\n    Result := ${0:X};\nend;"),
    s!("class", "Pascal class", "pascal", "", "type\n  ${1:TMyClass} = class\n  private\n    ${2:FValue: Integer;}\n  public\n    constructor Create;\n    ${0}\n  end;"),
    s!("record", "Pascal record", "pascal", "", "type\n  ${1:TPoint} = record\n    ${2:X, Y: Double;}\n  end;"),
    s!("for", "Pascal for loop", "pascal", "", "for ${1:I} := ${2:0} to ${3:N - 1} do\nbegin\n    ${0}\nend;"),
    s!("repeat", "Pascal repeat/until", "pascal", "", "repeat\n    ${1}\nuntil ${0:Done};"),
    s!("try", "Pascal try/except", "pascal", "", "try\n    ${1}\nexcept\n    on E: Exception do\n        WriteLn(E.Message);\nend;"),
    // --------------------------------------------------------------- Fortran
    s!("program", "Fortran program", "fortran", "", "program ${1:main}\n    implicit none\n    ${0:print *, 'Hello'}\nend program ${1:main}"),
    s!("module", "Fortran module", "fortran", "", "module ${1:my_mod}\n    implicit none\ncontains\n    ${0}\nend module ${1:my_mod}"),
    s!("subroutine", "Fortran subroutine", "fortran", "", "subroutine ${1:work}(${2:x})\n    real, intent(in) :: ${2:x}\n    ${0}\nend subroutine ${1:work}"),
    s!("function", "Fortran function", "fortran", "", "pure function ${1:f}(${2:x}) result(${3:res})\n    real, intent(in) :: ${2:x}\n    real :: ${3:res}\n    ${0:res = x}\nend function ${1:f}"),
    s!("do", "Fortran do loop", "fortran", "", "do ${1:i} = ${2:1}, ${3:n}\n    ${0}\nend do"),
    // ----------------------------------------------------------------- COBOL
    s!("program", "COBOL program", "cobol", "", "IDENTIFICATION DIVISION.\nPROGRAM-ID. ${1:HELLO}.\nDATA DIVISION.\nWORKING-STORAGE SECTION.\n${2}\nPROCEDURE DIVISION.\n    DISPLAY \"${0:Hello, COBOL}\".\n    STOP RUN."),
    s!("perform", "COBOL perform until", "cobol", "", "PERFORM UNTIL ${1:WS-DONE = 'Y'}\n    ${0}\nEND-PERFORM."),
    s!("if", "COBOL if/end-if", "cobol", "", "IF ${1:WS-COUNT > 0}\n    ${2}\nELSE\n    ${0}\nEND-IF."),
    // ------------------------------------------------------------------- Ada
    s!("package", "Ada package spec", "ada", "", "package ${1:My_Pkg} is\n    ${0}\nend ${1:My_Pkg};"),
    s!("body", "Ada package body", "ada", "", "package body ${1:My_Pkg} is\n    ${0}\nend ${1:My_Pkg};"),
    s!("procedure", "Ada procedure", "ada", "", "procedure ${1:Main} is\nbegin\n    ${0:null;}\nend ${1:Main};"),
    s!("function", "Ada function", "ada", "", "function ${1:Add}(${2:A, B : Integer}) return ${3:Integer} is\nbegin\n    return ${0:A + B};\nend ${1:Add};"),
    s!("for", "Ada for loop", "ada", "", "for ${1:I} in ${2:1 .. 10} loop\n    ${0}\nend loop;"),
    // ----------------------------------------------------------------- Gleam
    s!("fn", "Gleam public function", "gleam", "", "pub fn ${1:name}(${2:arg: String}) -> ${3:Result(String, String)} {\n    ${0}\n}"),
    s!("main", "Gleam main", "gleam", "", "import gleam/io\n\npub fn main() {\n    io.println(\"${0:Hello, Gleam!}\")\n}"),
    s!("type", "Gleam custom type", "gleam", "", "pub type ${1:State} {\n    ${2:Idle}\n    ${3:Running(Int)}\n}"),
    s!("case", "Gleam case expression", "gleam", "", "case ${1:value} {\n    Ok(${2:v}) -> ${3:v}\n    Error(${4:e}) -> ${0}\n}"),
    s!("test", "Gleam unit test", "gleam", "", "pub fn ${1:example}_test() {\n    ${0}\n}"),
    // ------------------------------------------------------------------ Mojo
    s!("fn", "Mojo strict fn", "mojo", "", "fn ${1:compute}(${2:x: Int}) -> ${3:Int}:\n    return ${0:x}"),
    s!("struct", "Mojo struct", "mojo", "", "struct ${1:Vec2}:\n    var x: ${2:Float64}\n    var y: ${2:Float64}\n\n    fn __init__(inout self, x: ${2:Float64}, y: ${2:Float64}):\n        self.x = x\n        self.y = y"),
    s!("main", "Mojo main", "mojo", "", "def main():\n    print(\"${0:Hello, Mojo!}\")"),
    // ------------------------------------------------------------------ WGSL
    s!("vs", "WGSL vertex shader", "wgsl", "", "@vertex\nfn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {\n    ${0:return vec4<f32>(0.0, 0.0, 0.0, 1.0);}\n}"),
    s!("fs", "WGSL fragment shader", "wgsl", "", "@fragment\nfn fs_main() -> @location(0) vec4<f32> {\n    ${0:return vec4<f32>(0.5, 0.2, 1.0, 1.0);}\n}"),
    s!("cs", "WGSL compute shader", "wgsl", "", "@compute @workgroup_size(${1:64})\nfn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {\n    ${0}\n}"),
    s!("struct", "WGSL struct", "wgsl", "", "struct ${1:Uniforms} {\n    ${2:mvp: mat4x4<f32>},\n};"),
    // ---------------------------------------------------------------- Prisma
    s!("model", "Prisma model", "prisma", "", "model ${1:User} {\n    id        String   @id @default(cuid())\n    createdAt DateTime @default(now())\n    updatedAt DateTime @updatedAt\n    ${0}\n}"),
    s!("enum", "Prisma enum", "prisma", "", "enum ${1:Role} {\n    ${2:USER}\n    ${3:ADMIN}\n}"),
    s!("datasource", "Prisma datasource", "prisma", "", "datasource db {\n    provider = \"${1:postgresql}\"\n    url      = env(\"${2:DATABASE_URL}\")\n}"),
    // ------------------------------------------------------------------- Nix
    s!("flake", "Nix flake", "nix", "", "{\n  description = \"${1:My project}\";\n  inputs.nixpkgs.url = \"github:NixOS/nixpkgs/nixos-unstable\";\n  outputs = { self, nixpkgs }: {\n    ${0}\n  };\n}"),
    s!("devshell", "Nix devShell", "nix", "", "pkgs.mkShell {\n  packages = with pkgs; [\n    ${0}\n  ];\n}"),
    s!("let", "Nix let/in", "nix", "", "let\n  ${1:name} = ${2:value};\nin\n  ${0:name}"),
    // ---------------------------------------------------------------- Elixir
    s!("defmodule", "Elixir module", "elixir", "", "defmodule ${1:MyApp.Module} do\n  @moduledoc \"${2}\"\n\n  ${0}\nend"),
    s!("def", "Elixir function", "elixir", "", "def ${1:name}(${2:arg}) do\n  ${0}\nend"),
    s!("defp", "Elixir private function", "elixir", "", "defp ${1:name}(${2:arg}) do\n  ${0}\nend"),
    s!("case", "Elixir case", "elixir", "", "case ${1:value} do\n  {:ok, ${2:result}} -> ${3:result}\n  {:error, ${4:reason}} -> ${0}\nend"),
    s!("with", "Elixir with chain", "elixir", "", "with {:ok, ${1:a}} <- ${2:step1()},\n     {:ok, ${3:b}} <- ${4:step2(a)} do\n  ${0:{:ok, b}}\nend"),
    s!("genserver", "Elixir GenServer", "elixir", "", "defmodule ${1:MyApp.Worker} do\n  use GenServer\n\n  def start_link(opts), do: GenServer.start_link(__MODULE__, opts, name: __MODULE__)\n\n  @impl true\n  def init(state), do: {:ok, state}\nend"),
    s!("test", "ExUnit test", "elixir", "", "test \"${1:does something}\" do\n  ${0:assert true}\nend"),
    // --------------------------------------------------------------- Haskell
    s!("module", "Haskell module", "haskell", "", "module ${1:Main} where\n\n${0}"),
    s!("fn", "Haskell function", "haskell", "", "${1:name} :: ${2:a -> a}\n${1:name} ${3:x} = ${0:x}"),
    s!("data", "Haskell data type", "haskell", "", "data ${1:MyType}\n  = ${2:CtorA}\n  | ${3:CtorB}\n  deriving (Show, Eq)"),
    s!("case", "Haskell case expression", "haskell", "", "case ${1:expr} of\n  Just ${2:x} -> ${3:x}\n  Nothing -> ${0}"),
    // ----------------------------------------------------------------- OCaml
    s!("module", "OCaml module", "ocaml", "", "module ${1:Name} = struct\n  ${0}\nend"),
    s!("match", "OCaml match", "ocaml", "", "match ${1:value} with\n| Some ${2:x} -> ${3:x}\n| None -> ${0}"),
    s!("type", "OCaml variant type", "ocaml", "", "type ${1:t} =\n  | ${2:A}\n  | ${3:B}"),
    // ------------------------------------------------------------------- F#
    s!("module", "F# module", "fsharp", "", "module ${1:MyModule}\n\n${0}"),
    s!("match", "F# match", "fsharp", "", "match ${1:value} with\n| Ok ${2:v} -> ${3:v}\n| Error ${4:e} -> ${0}"),
    s!("type", "F# record type", "fsharp", "", "type ${1:User} = {\n    Id: ${2:int}\n    Name: ${3:string}\n}"),
    // ------------------------------------------------------------------- Zig
    s!("main", "Zig main", "zig", "", "const std = @import(\"std\");\n\npub fn main() !void {\n    ${0:std.debug.print(\"Hello\\n\", .{});}\n}"),
    s!("fn", "Zig function", "zig", "", "pub fn ${1:name}(${2:x: i32}) ${3:i32} {\n    return ${0:x};\n}"),
    s!("test", "Zig unit test", "zig", "", "test \"${1:behavior}\" {\n    try std.testing.expect(${0:true});\n}"),
    // ------------------------------------------------------------------- Nim
    s!("proc", "Nim proc", "nim", "", "proc ${1:name}(${2:x: int}): ${3:int} =\n  ${0:x}"),
    s!("test", "Nim unittest", "nim", "", "test \"${1:behavior}\":\n  check ${0:true}"),
    // --------------------------------------------------------------- Crystal
    s!("class", "Crystal class", "crystal", "", "class ${1:Name}\n  def initialize(${2})\n    ${0}\n  end\nend"),
    // --------------------------------------------------------------- Clojure
    s!("defn", "Clojure defn", "clojure", "", "(defn ${1:name}\n  \"${2:doc}\"\n  [${3:x}]\n  ${0:x})"),
    s!("ns", "Clojure namespace", "clojure", "", "(ns ${1:app.core}\n  (:require [${2:clojure.string :as str}]))"),
    // ----------------------------------------------------------------- Julia
    s!("function", "Julia function", "julia", "", "function ${1:name}(${2:x})\n    ${0:x}\nend"),
    s!("struct", "Julia struct", "julia", "", "struct ${1:Point}\n    ${2:x::Float64}\n    ${3:y::Float64}\nend"),
    // --------------------------------------------------- Frontend frameworks
    s!("remix_loader", "Remix loader", "typescript", "remix", "export async function loader({ params }: LoaderFunctionArgs) {\n    return json({ ${0} });\n}"),
    s!("remix_action", "Remix action", "typescript", "remix", "export async function action({ request }: ActionFunctionArgs) {\n    const form = await request.formData();\n    return redirect(\"${0:/}\");\n}"),
    s!("nuxt_handler", "Nuxt Nitro handler", "typescript", "nuxt", "export default defineEventHandler(async (event) => {\n    return { ${0:ok: true} };\n});"),
    s!("nuxt_config", "Nuxt config", "typescript", "nuxt", "export default defineNuxtConfig({\n    devtools: { enabled: true },\n    ${0}\n});"),
    s!("qwik_comp", "Qwik component$", "typescript", "qwik", "export const ${1:MyComponent} = component$(() => {\n    return <div>${0}</div>;\n});"),
    s!("qwik_loader", "Qwik routeLoader$", "typescript", "qwik", "export const use${1:Data} = routeLoader$(async () => {\n    return { ${0} };\n});"),
    s!("htmx_get", "HTMX GET fragment", "html", "htmx", "<button hx-get=\"${1:/api/fragment}\" hx-target=\"${2:#content}\" hx-swap=\"${3:innerHTML}\">${0:Load}</button>"),
    s!("htmx_post", "HTMX POST form", "html", "htmx", "<form hx-post=\"${1:/api/submit}\" hx-target=\"${2:#result}\" hx-swap=\"${3:outerHTML}\">\n    ${0}\n</form>"),
    s!("tw_flex", "Tailwind flex center", "html", "tailwind", "class=\"flex items-center justify-center gap-${1:2}\""),
    s!("tw_card", "Tailwind card", "html", "tailwind", "<div class=\"rounded-xl border border-zinc-800 bg-zinc-900/80 p-${1:4} shadow-lg\">\n    ${0}\n</div>"),
    // ---------------------------------------------------- Backend frameworks
    s!("phx_live", "Phoenix LiveView", "elixir", "phoenix", "defmodule ${1:MyAppWeb.PageLive} do\n  use ${2:MyAppWeb}, :live_view\n\n  @impl true\n  def mount(_params, _session, socket), do: {:ok, socket}\n\n  @impl true\n  def render(assigns) do\n    ~H\"\"\"\n    <div>${0}</div>\n    \"\"\"\n  end\nend"),
    s!("ecto_schema", "Ecto schema", "elixir", "phoenix", "schema \"${1:items}\" do\n  field :${2:name}, :string\n  timestamps()\nend"),
    s!("nest_ctrl", "NestJS controller", "typescript", "nestjs", "@Controller('${1:items}')\nexport class ${2:ItemsController} {\n    @Get()\n    findAll() {\n        return ${0:[]};\n    }\n}"),
    s!("nest_svc", "NestJS injectable service", "typescript", "nestjs", "@Injectable()\nexport class ${1:ItemsService} {\n    ${0}\n}"),
    s!("aspnet_api", "ASP.NET Core MapGet", "csharp", "aspnet", "app.MapGet(\"/${1:api/health}\", () => Results.Ok(new { status = \"${0:ok}\" }));"),
    s!("aspnet_ctrl", "ASP.NET Core Controller", "csharp", "aspnet", "[ApiController]\n[Route(\"api/[controller]\")]\npublic class ${1:ItemsController} : ControllerBase\n{\n    [HttpGet]\n    public IActionResult Get() => Ok(${0});\n}"),
    s!("sinatra_get", "Sinatra route", "ruby", "sinatra", "get '/${1:path}' do\n  content_type :json\n  { status: '${0:ok}' }.to_json\nend"),
    s!("litestar_ctrl", "Litestar controller", "python", "litestar", "class ${1:ItemController}(Controller):\n    path = \"/${2:items}\"\n\n    @get()\n    async def list_items(self) -> list[dict]:\n        return ${0:[]}"),
    s!("hono_route", "Hono route", "typescript", "hono", "app.${1:get}('/${2:api/health}', (c) => c.json({ status: '${0:ok}' }));"),
    s!("trpc_router", "tRPC router", "typescript", "trpc", "export const ${1:appRouter} = router({\n    ${2:hello}: publicProcedure.query(() => ({ message: '${0:ok}' })),\n});"),
];

/// All snippet items for a language + active framework overlays.
pub fn snippet_items(language_id: &str, frameworks: &[String]) -> Vec<CompletionItem> {
    SNIPPETS
        .iter()
        .filter(|snippet| {
            snippet.language == language_id
                && (snippet.framework.is_empty()
                    || frameworks.iter().any(|fw| fw == snippet.framework))
        })
        .map(|snippet| {
            let label = if snippet.framework.is_empty() {
                snippet.prefix.to_string()
            } else {
                format!("{} [{}]", snippet.prefix, snippet.framework)
            };
            CompletionItem::new(&label, snippet.detail, CompletionKind::Snippet, snippet.body, 20)
                .with_doc(&format!(
                    "{} snippet for {}{}",
                    snippet.detail,
                    language_id,
                    if snippet.framework.is_empty() {
                        String::new()
                    } else {
                        format!(" / {}", snippet.framework)
                    }
                ))
        })
        .collect()
}

/// Expand a snippet body into plain text and the cursor offset (in chars).
///
/// Supports `$0`, `$1`, `${1:default}` and escaped `\$`. The cursor is placed at
/// `$0` when present, otherwise at the first tab stop.
pub fn snippet_cursor(body: &str) -> (String, usize) {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    let mut cursor: Option<usize> = None;
    let mut first_stop: Option<usize> = None;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '$' {
            out.push('$');
            i += 2;
            continue;
        }
        if ch != '$' {
            out.push(ch);
            i += 1;
            continue;
        }
        // Parse placeholder.
        let mut j = i + 1;
        if j >= chars.len() {
            out.push('$');
            i += 1;
            continue;
        }
        if chars[j] == '{' {
            j += 1;
            let mut num = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                num.push(chars[j]);
                j += 1;
            }
            if num.is_empty() || j >= chars.len() || (chars[j] != ':' && chars[j] != '}') {
                out.push('$');
                i += 1;
                continue;
            }
            let stop: usize = num.parse().unwrap_or(0);
            let position = out.chars().count();
            if stop == 0 {
                cursor = Some(position);
            } else if first_stop.is_none() {
                first_stop = Some(position);
            }
            if chars[j] == ':' {
                j += 1;
                let mut depth = 1usize;
                while j < chars.len() && depth > 0 {
                    if chars[j] == '{' {
                        depth += 1;
                    } else if chars[j] == '}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    out.push(chars[j]);
                    j += 1;
                }
            }
            if j < chars.len() && chars[j] == '}' {
                j += 1;
            }
            i = j;
            continue;
        }
        if chars[j].is_ascii_digit() {
            let mut num = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                num.push(chars[j]);
                j += 1;
            }
            let stop: usize = num.parse().unwrap_or(0);
            let position = out.chars().count();
            if stop == 0 {
                cursor = Some(position);
            } else if first_stop.is_none() {
                first_stop = Some(position);
            }
            i = j;
            continue;
        }
        out.push('$');
        i += 1;
    }
    let cursor = cursor.or(first_stop).unwrap_or_else(|| out.chars().count());
    (out, cursor)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymbolKind {
    Function,
    Type,
    Constant,
}

struct Symbol {
    name: String,
    kind: SymbolKind,
    line: usize,
}

fn is_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
}

fn is_keyword(language: &LanguageDef, word: &str) -> bool {
    language.keywords.iter().any(|kw| *kw == word || kw.eq_ignore_ascii_case(word))
}

/// Extract the identifier prefix before the cursor (char column, 0-based)
/// and the trigger character directly before that prefix (e.g. `.`).
pub fn word_prefix(line: &str, col: usize) -> (String, Option<char>) {
    let chars: Vec<char> = line.chars().collect();
    let end = col.min(chars.len());
    let mut start = end;
    while start > 0 && is_ident_char(chars[start - 1]) {
        start -= 1;
    }
    let prefix: String = chars[start..end].iter().collect();
    let trigger = if start > 0 { Some(chars[start - 1]) } else { None };
    (prefix, trigger)
}

/// Compute completion items for the cursor position.
///
/// `line_idx` and `char_col` are 0-based (char column within the line).
pub fn completions_for(
    language: &LanguageDef,
    text: &str,
    line_idx: usize,
    char_col: usize,
    frameworks: &[String],
) -> Vec<CompletionItem> {
    let lines: Vec<&str> = text.split('\n').collect();
    let current = lines.get(line_idx).copied().unwrap_or("");
    let (prefix, trigger) = word_prefix(current, char_col);
    let prefix_lower = prefix.to_ascii_lowercase();
    let member_access = trigger == Some('.');

    let mut items: Vec<CompletionItem> = Vec::new();
    if member_access {
        items.extend(member_completions(language.id, frameworks));
    } else {
        items.extend(snippet_items(language.id, frameworks));

        for keyword in language.keywords {
            let mut item = CompletionItem::new(keyword, "keyword", CompletionKind::Keyword, keyword, 60);
            item.documentation = Some(format!("`{keyword}` keyword in {}", language.name));
            items.push(item);
        }
        for ty in language.types {
            items.push(CompletionItem::new(ty, "type", CompletionKind::Type, ty, 55));
        }
        for symbol in scan_symbols(language, text) {
            let (kind, detail, priority) = match symbol.kind {
                SymbolKind::Function => (CompletionKind::Function, format!("function · line {}", symbol.line), 10),
                SymbolKind::Type => (CompletionKind::Type, format!("type · line {}", symbol.line), 12),
                SymbolKind::Constant => (CompletionKind::Constant, format!("constant · line {}", symbol.line), 14),
            };
            items.push(CompletionItem::new(&symbol.name, &detail, kind, &symbol.name, priority));
        }
        // Local identifiers gathered from the document.
        for (name, count) in local_identifiers(language, text) {
            items.push(CompletionItem::new(
                &name,
                &format!("identifier · {count} use{}", if count == 1 { "" } else { "s" }),
                CompletionKind::Variable,
                &name,
                80,
            ));
        }
    }

    if !prefix.is_empty() {
        items.retain(|item| {
            let label = item.label.to_ascii_lowercase();
            label.starts_with(&prefix_lower) || (!member_access && label.contains(&prefix_lower))
        });
        // Rank prefix matches before substring matches.
        for item in &mut items {
            let label = item.label.to_ascii_lowercase();
            if !label.starts_with(&prefix_lower) {
                item.priority = item.priority.saturating_add(40);
            }
        }
    }

    items.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then_with(|| a.label.to_ascii_lowercase().cmp(&b.label.to_ascii_lowercase()))
    });
    let mut seen = std::collections::HashSet::new();
    items.retain(|item| seen.insert(item.label.clone()));
    let cap = if prefix.is_empty() { 80 } else { 120 };
    items.truncate(cap);
    items
}

fn member_completions(language_id: &str, frameworks: &[String]) -> Vec<CompletionItem> {
    let mut out = Vec::new();
    let mut push = |label: &str, detail: &str, kind: CompletionKind, insert: &str, priority: u16| {
        out.push(CompletionItem::new(label, detail, kind, insert, priority));
    };
    match language_id {
        "javascript" | "typescript" => {
            for (name, detail, insert) in [
                ("then", "Promise.then", "then((${1:result}) => {\n    ${0}\n})"),
                ("catch", "Promise.catch", "catch((${1:error}) => {\n    ${0}\n})"),
                ("map", "Array.map", "map((${1:item}) => ${2:item})"),
                ("filter", "Array.filter", "filter((${1:item}) => ${2:condition})"),
                ("reduce", "Array.reduce", "reduce((${1:acc}, ${2:item}) => ${3:acc}, ${4:initial})"),
                ("forEach", "Array.forEach", "forEach((${1:item}) => {\n    ${0}\n})"),
                ("find", "Array.find", "find((${1:item}) => ${2:condition})"),
                ("includes", "Array/String.includes", "includes(${1:value})"),
                ("push", "Array.push", "push(${1:value})"),
                ("pop", "Array.pop", "pop()"),
                ("slice", "Array/String.slice", "slice(${1:start}, ${2:end})"),
                ("split", "String.split", "split(${1:separator})"),
                ("join", "Array.join", "join(${1:separator})"),
                ("trim", "String.trim", "trim()"),
                ("toLowerCase", "String.toLowerCase", "toLowerCase()"),
                ("toUpperCase", "String.toUpperCase", "toUpperCase()"),
                ("replace", "String.replace", "replace(${1:search}, ${2:replacement})"),
                ("startsWith", "String.startsWith", "startsWith(${1:value})"),
                ("endsWith", "String.endsWith", "endsWith(${1:value})"),
                ("length", "length property", "length"),
                ("log", "console.log", "log(${1:value})"),
                ("json", "Response.json", "json()"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
            if frameworks.iter().any(|fw| fw == "react") {
                push("useState", "React hook", CompletionKind::Method, "useState(${1:initial})", 18);
                push("useEffect", "React effect", CompletionKind::Snippet, "useEffect(() => {\n    ${1}\n    return () => {\n        ${2}\n    };\n}, [${3}]);", 18);
                push("useMemo", "React memo", CompletionKind::Method, "useMemo(() => ${1:compute}, [${2:deps}])", 18);
            }
        }
        "rust" => {
            for (name, detail, insert) in [
                ("unwrap", "Result/Option.unwrap", "unwrap()"),
                ("unwrap_or", "Result/Option.unwrap_or", "unwrap_or(${1:default})"),
                ("expect", "Result/Option.expect", "expect(\"${1:message}\")"),
                ("map", "Option/Iterator.map", "map(|${1:x}| ${2:x})"),
                ("filter", "Iterator.filter", "filter(|${1:x}| ${2:condition})"),
                ("collect", "Iterator.collect", "collect::<${1:Vec<_>>}()"),
                ("iter", "IntoIterator.iter", "iter()"),
                ("iter_mut", "IntoIterator.iter_mut", "iter_mut()"),
                ("clone", "Clone.clone", "clone()"),
                ("to_string", "ToString.to_string", "to_string()"),
                ("len", "len()", "len()"),
                ("is_empty", "is_empty()", "is_empty()"),
                ("push", "Vec/String.push", "push(${1:value})"),
                ("sort", "Slice.sort", "sort()"),
                ("into", "Into.into", "into()"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
        }
        "python" => {
            for (name, detail, insert) in [
                ("append", "list.append", "append(${1:item})"),
                ("extend", "list.extend", "extend(${1:items})"),
                ("pop", "list/dict.pop", "pop(${1:key})"),
                ("keys", "dict.keys", "keys()"),
                ("values", "dict.values", "values()"),
                ("items", "dict.items", "items()"),
                ("get", "dict.get", "get(${1:key}, ${2:default})"),
                ("format", "str.format", "format(${1:args})"),
                ("strip", "str.strip", "strip()"),
                ("split", "str.split", "split(${1:sep})"),
                ("join", "str.join", "join(${1:iterable})"),
                ("lower", "str.lower", "lower()"),
                ("upper", "str.upper", "upper()"),
                ("replace", "str.replace", "replace(${1:old}, ${2:new})"),
                ("startswith", "str.startswith", "startswith(${1:prefix})"),
                ("read", "file.read", "read()"),
                ("write", "file.write", "write(${1:text})"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
        }
        "c" | "cpp" => {
            for (name, detail, insert) in [
                ("size", "container.size", "size()"),
                ("empty", "container.empty", "empty()"),
                ("push_back", "vector.push_back", "push_back(${1:value})"),
                ("begin", "container.begin", "begin()"),
                ("end", "container.end", "end()"),
                ("data", "container.data", "data()"),
                ("c_str", "string.c_str", "c_str()"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
        }
        "java" => {
            for (name, detail, insert) in [
                ("length", "array.length", "length"),
                ("size", "collection.size", "size()"),
                ("get", "list.get", "get(${1:index})"),
                ("put", "map.put", "put(${1:key}, ${2:value})"),
                ("add", "collection.add", "add(${1:value})"),
                ("stream", "collection.stream", "stream()"),
                ("map", "Stream.map", "map(${1:x} -> ${2:x})"),
                ("filter", "Stream.filter", "filter(${1:x} -> ${2:true})"),
                ("collect", "Stream.collect", "collect(Collectors.toList())"),
                ("toString", "Object.toString", "toString()"),
                ("equals", "Object.equals", "equals(${1:other})"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
        }
        "csharp" => {
            for (name, detail, insert) in [
                ("Length", "string/array length", "Length"),
                ("Count", "collection count", "Count"),
                ("ToString", "Object.ToString", "ToString()"),
                ("Select", "LINQ Select", "Select(x => ${1:x})"),
                ("Where", "LINQ Where", "Where(x => ${2:true})"),
                ("FirstOrDefault", "LINQ FirstOrDefault", "FirstOrDefault()"),
                ("Add", "collection.Add", "Add(${1:item})"),
                ("Contains", "collection.Contains", "Contains(${1:item})"),
                ("ToList", "LINQ ToList", "ToList()"),
                ("ConfigureAwait", "Task.ConfigureAwait", "ConfigureAwait(false)"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
        }
        "go" => {
            for (name, detail, insert) in [
                ("Error", "error.Error", "Error()"),
                ("String", "fmt.Stringer", "String()"),
                ("Len", "sort.Interface.Len", "Len()"),
                ("Close", "io.Closer.Close", "Close()"),
            ] {
                push(name, detail, CompletionKind::Method, insert, 15);
            }
        }
        _ => {}
    }
    out
}

fn stripped_modifiers(line: &str) -> &str {
    const MODIFIERS: &[&str] = &[
        "pub(crate) ", "pub ", "export ", "default ", "public ", "private ", "protected ",
        "internal ", "static ", "async ", "await ", "extern ", "unsafe ", "virtual ",
        "override ", "inline ", "abstract ", "final ", "sealed ", "readonly ", "const ",
        "declare ", "open ", "suspend ", "partial ", "mut ", "ref ",
    ];
    let mut rest = line.trim_start();
    loop {
        let mut changed = false;
        for modifier in MODIFIERS {
            if let Some(stripped) = rest.strip_prefix(modifier) {
                rest = stripped.trim_start();
                changed = true;
            }
        }
        if !changed {
            return rest;
        }
    }
}

fn scan_symbols(language: &LanguageDef, text: &str) -> Vec<Symbol> {
    let mut symbols = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("/*") {
            continue;
        }
        let rest = stripped_modifiers(trimmed);
        let mut declaration: Option<(&str, SymbolKind)> = None;
        for prefix in ["fn ", "func ", "fun ", "function ", "def ", "sub ", "proc "]
        {
            if let Some(after) = rest.strip_prefix(prefix) {
                // Go methods: `func (r *Receiver) Name(`.
                let after = if let Some(close) = after.strip_prefix('(') {
                    close.find(')').map(|i| close[i + 1..].trim_start()).unwrap_or(after)
                } else {
                    after
                };
                let after = after.strip_prefix("async ").unwrap_or(after);
                declaration = Some((after, SymbolKind::Function));
                break;
            }
        }
        if declaration.is_none() {
            for prefix in ["class ", "struct ", "enum ", "interface ", "trait ", "record ", "object ", "union ", "protocol ", "actor "] {
                if let Some(after) = rest.strip_prefix(prefix) {
                    declaration = Some((after, SymbolKind::Type));
                    break;
                }
            }
        }
        if declaration.is_none() {
            for prefix in ["type ", "typealias "] {
                if let Some(after) = rest.strip_prefix(prefix) {
                    declaration = Some((after, SymbolKind::Type));
                    break;
                }
            }
        }
        if declaration.is_none() {
            for prefix in ["const ", "static ", "let ", "var ", "val "] {
                if let Some(after) = rest.strip_prefix(prefix) {
                    let kind = if prefix.starts_with("const") || prefix.starts_with("static") {
                        SymbolKind::Constant
                    } else {
                        SymbolKind::Type
                    };
                    declaration = Some((after.trim_start_matches("mut ").trim_start_matches("val "), kind));
                    break;
                }
            }
            // C-style function definitions: `ReturnType name(args) {`.
            if declaration.is_none()
                && matches!(language.lexer, crate::languages::LexerKind::CLike)
                && rest.contains('(')
                && (rest.ends_with('{') || rest.ends_with(';') == false && rest.contains(") "))
            {
                let before_paren = rest.split('(').next().unwrap_or("");
                if let Some(name) = before_paren.split_whitespace().last() {
                    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':' || c == '~')
                        && !matches!(name, "if" | "for" | "while" | "switch" | "catch" | "return" | "sizeof")
                        && !before_paren.contains('=')
                    {
                        declaration = Some((name, SymbolKind::Function));
                    }
                }
            }
        }
        if let Some((after, kind)) = declaration {
            let name: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if name.len() >= 2
                && !name.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true)
                && !is_keyword(language, &name)
            {
                symbols.push(Symbol {
                    name,
                    kind,
                    line: line_no,
                });
            }
        }
    }
    symbols.sort_by(|a, b| a.name.cmp(&b.name));
    symbols.dedup_by(|a, b| a.name == b.name);
    symbols
}

fn local_identifiers(language: &LanguageDef, text: &str) -> Vec<(String, usize)> {
    use std::collections::HashMap;
    let mut counts: HashMap<String, usize> = HashMap::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_alphabetic() || ch == '_' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            if word.len() >= 3 && !is_keyword(language, &word) && !language.types.contains(&word.as_str()) {
                *counts.entry(word).or_insert(0) += 1;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.truncate(60);
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::languages::language_by_id;

    #[test]
    fn snippet_expansion_sets_cursor_at_zero_stop() {
        let (text, cursor) = snippet_cursor("fn ${1:name}() {\n    ${0}\n}");
        assert_eq!(text, "fn name() {\n    \n}");
        assert_eq!(text.chars().collect::<Vec<_>>()[cursor], '\n');
        assert_eq!(cursor, "fn name() {\n    ".chars().count());

        let (text, cursor) = snippet_cursor("std::cout << ${1:value} << std::endl;");
        assert_eq!(text, "std::cout << value << std::endl;");
        assert_eq!(cursor, "std::cout << ".chars().count());
    }

    #[test]
    fn keyword_and_symbol_completions_filter_by_prefix() {
        let rust = language_by_id("rust").unwrap();
        let text = "pub struct Widget { value: i32 }\nfn render_widget(w: &Widget) {\n    ren\n}\n";
        let items = completions_for(rust, text, 2, 7, &[]);
        assert!(items.iter().any(|i| i.label == "render_widget" && i.kind == CompletionKind::Function), "{items:?}");
        assert!(items.iter().all(|i| i.label.to_ascii_lowercase().contains("ren")), "{items:?}");

        let text = "pub struct Widget { value: i32 }\nfn main() {\n    Wid\n}\n";
        let items = completions_for(rust, text, 2, 7, &[]);
        assert!(items.iter().any(|i| i.label == "Widget" && i.kind == CompletionKind::Type), "{items:?}");
    }

    #[test]
    fn framework_snippets_and_member_completions() {
        let ts = language_by_id("typescript").unwrap();
        let fw = vec!["react".to_string(), "tauri".to_string()];
        let items = completions_for(ts, "function App() {\n  \n}", 1, 2, &fw);
        assert!(items.iter().any(|i| i.label.starts_with("react_component")), "{items:?}");
        assert!(items.iter().any(|i| i.label.starts_with("tauri_invoke")), "{items:?}");

        let items = completions_for(ts, "function App() {\n  ret\n}", 1, 5, &fw);
        assert!(items.iter().any(|i| i.label == "return"), "{items:?}");

        let items = completions_for(ts, "const x = promise.th\n", 0, 21, &fw);
        assert!(items.iter().any(|i| i.label == "then" && i.kind == CompletionKind::Method), "{items:?}");
    }

    #[test]
    fn python_and_go_snippets_exist() {
        let py = language_by_id("python").unwrap();
        let fw = vec!["fastapi".to_string()];
        let items = completions_for(py, "", 0, 0, &fw);
        assert!(items.iter().any(|i| i.label == "def"));
        assert!(items.iter().any(|i| i.label == "fastapi_route [fastapi]"), "{items:?}");

        let go = language_by_id("go").unwrap();
        let items = completions_for(go, "package main\nfunc ", 1, 5, &[]);
        assert!(items.iter().any(|i| i.label == "func"));
    }

    #[test]
    fn expanded_languages_and_frameworks_provide_snippets() {
        for lang_id in [
            "pascal", "fortran", "cobol", "ada", "gleam", "mojo", "wgsl", "prisma", "nix",
            "elixir", "haskell", "ocaml", "fsharp", "zig", "nim", "crystal", "clojure", "julia",
        ] {
            let items = snippet_items(lang_id, &[]);
            assert!(
                !items.is_empty(),
                "expected real snippets for language '{lang_id}'"
            );
        }

        for (lang_id, fw) in [
            ("typescript", "remix"),
            ("typescript", "nuxt"),
            ("typescript", "qwik"),
            ("html", "htmx"),
            ("html", "tailwind"),
            ("elixir", "phoenix"),
            ("typescript", "nestjs"),
            ("csharp", "aspnet"),
            ("ruby", "sinatra"),
            ("python", "litestar"),
            ("typescript", "hono"),
            ("typescript", "trpc"),
        ] {
            let items = snippet_items(lang_id, &[fw.to_string()]);
            assert!(
                items.iter().any(|i| i.label.contains(&format!("[{fw}]"))),
                "expected framework snippets for '{fw}' on '{lang_id}'"
            );
        }
    }
}
