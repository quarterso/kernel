//! The compiler's message again, in words a beginner knows. Every answer is tied to what the message said: the
//! names in it come out of the message, and a message we do not know gets no answer at all.

/// What went wrong, why the compiler cares, and one thing to try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plain {
    pub title: String,
    pub why: String,
    pub try_this: String,
}

struct Entry {
    /// Message shapes. `{}` is a part we keep, `*` is a part we do not.
    says: &'static [&'static str],
    /// When set, the first kept part must be one of these.
    only: &'static [&'static str],
    title: &'static str,
    why: &'static str,
    try_this: &'static str,
}

const fn e(
    says: &'static [&'static str],
    title: &'static str,
    why: &'static str,
    try_this: &'static str,
) -> Entry {
    Entry {
        says,
        only: &[],
        title,
        why,
        try_this,
    }
}

const fn only(names: &'static [&'static str], entry: Entry) -> Entry {
    Entry {
        only: names,
        ..entry
    }
}

/// Names from the standard headers that beginners meet first.
const HEADERS: &[&str] = &[
    "bool",
    "true",
    "false",
    "uint8_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "int8_t",
    "int16_t",
    "int32_t",
    "int64_t",
    "uintptr_t",
    "UINT32_MAX",
    "UINT64_MAX",
    "NULL",
    "size_t",
    "ptrdiff_t",
    "INT_MAX",
    "INT_MIN",
    "UINT_MAX",
    "LONG_MAX",
    "CHAR_BIT",
    "FILE",
    "stdin",
    "stdout",
    "stderr",
    "EOF",
    "errno",
    "EXIT_SUCCESS",
    "EXIT_FAILURE",
    "M_PI",
    "ssize_t",
];

const MATH: &[&str] = &[
    "sqrt", "sqrtf", "pow", "powf", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh",
    "cosh", "tanh", "exp", "exp2", "log", "log2", "log10", "floor", "ceil", "round", "trunc",
    "fabs", "fmod", "hypot", "cbrt", "lround", "fmax", "fmin",
];

/// The table. The first entry that fits wins, so narrow shapes come before wide ones.
#[rustfmt::skip]
const TABLE: &[Entry] = &[
    // Names the compiler does not know.
    e(&["call to undeclared library function '{}' with type*", "incompatible implicit declaration of built-in function '{}'", "implicitly declaring library function '{}' with type*"],
      "{0} needs its header",
      "{0} is a standard library function, but this file has not included the header that declares it.",
      "Add the #include for {0} at the top of the file. `man 3 {0}` names the header."),
    e(&["call to undeclared function '{}'*", "implicit declaration of function '{}'*", "'{}' undefined; assuming extern returning int"],
      "{0} is called before the compiler has seen it",
      "C reads a file from top to bottom. At this line nothing has said what {0} takes or returns.",
      "Check the spelling. If {0} is yours, put its prototype above this line or in a header you include. If it comes from a library, include that header."),
    only(HEADERS, e(&["use of undeclared identifier '{}'*", "'{}' undeclared (first use in this function)*", "'{}' undeclared here (not in a function)*", "unknown type name '{}'*", "'{}': undeclared identifier"],
      "{0} needs its header",
      "{0} is not built into the language. A standard header declares it, and this file has not included that one.",
      "bool, true and false are in <stdbool.h>. uint32_t and friends are in <stdint.h>, NULL and size_t in <stddef.h>, INT_MAX in <limits.h>, EOF and FILE in <stdio.h>, EXIT_FAILURE in <stdlib.h>, errno in <errno.h>, M_PI in <math.h>.")),
    e(&["use of undeclared identifier '{}'*", "'{}' undeclared (first use in this function)*", "'{}' undeclared here (not in a function)*", "'{}': undeclared identifier"],
      "{0} has not been declared here",
      "The compiler does not know the name {0} at this point. A name only works after its declaration, and only inside the braces it was declared in.",
      "Check the spelling and the capital letters. If {0} is declared inside an inner block, move the declaration out. If it comes from a library, include the header."),
    e(&["unknown type name '{}'*"],
      "{0} is not a type the compiler knows",
      "A type must be declared, or its header included, before this line.",
      "Check the spelling. If {0} is a struct, write `struct {0}` or add a typedef. If it comes from a header, include it above this line."),
    // Before the next one, which would take the whole message for a file name.
    e(&["cannot find -l{}: *", "cannot find -l{}", "unable to find library -l{}", "library '{}' not found", "library not found for -l{}"],
      "The library {0} was not found",
      "The linker looked for it in its folders and it was not there.",
      "Check the name after -l. The library may need to be installed, or its folder given with -L."),
    e(&["'{}' file not found", "{}: No such file or directory", "Cannot open include file: '{}'*"],
      "The file {0} was not found",
      "The compiler looked in the folders it knows and {0} was not in any of them.",
      "Check the name and the folder. Use quotes for your own headers and <> for system ones. A header in another folder needs an -I flag."),

    // Punctuation. The line named is often one after the real spot.
    e(&["expected ';' before*", "expected ';' after*", "expected ';' at end of*", "expected ';' in*", "expected ';'", "expected ';', identifier or '('*", "expected ',' or ';'*", "syntax error: missing ';' before*", "expected '=', ',', ';', 'asm' or '__attribute__'*", "expected ':', ',', ';', '}' or '__attribute__'*"],
      "A semicolon is missing",
      "The compiler reached something new while the last statement was still open.",
      "Look at the end of this line and of the line above it, and add the semicolon."),
    e(&["extraneous closing brace ('}')*", "expected identifier or '(' before '}' token"],
      "One closing brace too many",
      "This } closes nothing. Either it is extra, or an earlier } closed the function too soon.",
      "Match the braces from the top of the function. Formatting the file makes the odd one easy to see."),
    e(&["expected '}'*", "expected declaration or statement at end of input", "unexpected end of file found*"],
      "A closing brace is missing",
      "The file ended while a { was still open.",
      "Match the braces from the last function you edited. Formatting the file makes the open one easy to see."),
    e(&["expected ')'*", "expected ',' or ')'*", "expected ';', ',' or ')' before*"],
      "A closing parenthesis is missing",
      "A ( on this line has no matching ) where the compiler expected one.",
      "Count the parentheses on this line. Also check for a missing comma between arguments or a missing quote."),
    e(&["missing terminating '{}' character", "missing terminating {} character"],
      "A quote is never closed",
      "Text that starts with {0} must end with {0} on the same line.",
      "Add the closing {0}. To put a quote inside text, write a backslash before it."),
    e(&["'else' without a previous 'if'*", "illegal else without matching if"],
      "This else has no if",
      "Only one statement, or one block in braces, may sit between an if and its else.",
      "Look for a stray semicolon after the if, or add braces around its body."),
    e(&["expected identifier or '('*"],
      "A name was expected here",
      "The compiler was reading a declaration and found something that cannot start or continue one.",
      "Look for a statement outside any function, a ; right after a function's ), or a C keyword used as a name."),
    e(&["expected expression*"],
      "A value was expected here",
      "Something on this line is missing or extra, so the compiler could not read an expression.",
      "Look for an extra operator, a missing operand, or an else whose if was already closed."),
    e(&["expected parameter declarator*", "expected declaration specifiers*"],
      "A type was expected here",
      "Each parameter in a function needs its type, and only declarations may stand outside functions.",
      "Write the type before the name, and move statements inside a function."),

    // Declarations that disagree.
    e(&["conflicting types for '{}'*"],
      "{0} is declared in two different ways",
      "This declaration of {0} does not match an earlier one. The return type or the parameters differ.",
      "Make the prototype and the definition the same. If {0} is called above its prototype, move the prototype up."),
    e(&["static declaration of '{}' follows non-static declaration*"],
      "{0} is static here but not where it was declared first",
      "static keeps {0} inside this file. The earlier declaration says other files may use it.",
      "Put static on both, or on neither."),
    e(&["redefinition of '{}'*", "redeclaration of '{}'*", "redeclaration of enumerator '{}'", "'{}': redefinition*"],
      "{0} is defined twice",
      "The same scope already has a {0}.",
      "Rename one, or remove the type from the second to make it an assignment. If it sits in a header, add include guards."),
    e(&["return type of 'main' is not 'int'*", "'main' must return 'int'"],
      "main must return int",
      "The system reads the number main returns to know if the program worked.",
      "Write `int main(void)` and end with `return 0;`."),
    e(&["type specifier missing, defaults to 'int'*", "type defaults to 'int' in declaration of*", "return type defaults to 'int'*"],
      "A type is missing",
      "Old C guessed int when no type was written. Modern C does not.",
      "Write the type before the name."),
    e(&["a function declaration without a prototype is deprecated*", "function declaration isn't a prototype*", "this function declaration is not a prototype"],
      "Empty parentheses do not mean no parameters",
      "In C before C23, `f()` says nothing about the parameters, so wrong calls are not caught.",
      "Write `f(void)` when the function takes nothing."),
    e(&["non-void function does not return a value*", "control reaches end of non-void function*", "'{}': must return a value", "'{}': not all control paths return a value"],
      "Some path reaches the end without a return",
      "The function promises a value. When it ends without return, the caller reads garbage.",
      "Add a return at the end, and check what happens when every if and loop condition is false."),
    e(&["non-void function '{}' should return a value*"],
      "{0} must return a value here",
      "{0} promises a value, but this return gives none.",
      "Return a value, or make {0} a void function."),
    e(&["void function '{}' should not return a value*"],
      "{0} is void and cannot return a value",
      "A void function gives nothing back to its caller.",
      "Write a plain `return;`, or change the return type of {0}."),
    e(&["'return' with a value, in function returning void*"],
      "A void function cannot return a value",
      "A void function gives nothing back to its caller.",
      "Write a plain `return;`, or change the return type."),
    e(&["'return' with no value, in function returning non-void*"],
      "This return needs a value",
      "The function promises a value, but this return gives none.",
      "Return a value, or make the function void."),

    // Calls.
    e(&["too few arguments to function call, {}", "too few arguments to function call, {}; *"],
      "The call is missing an argument",
      "The message counts them: {0}.",
      "Compare the call with the prototype and add what is missing, in the same order."),
    e(&["too few arguments to function '{}'*", "'{}': too few arguments for call"],
      "The call to {0} is missing an argument",
      "{0} was declared with more parameters than this call gives it.",
      "Compare the call with the prototype of {0} and add what is missing, in the same order."),
    e(&["too many arguments to function call, {}", "too many arguments to function call, {}; *"],
      "The call has an argument too many",
      "The message counts them: {0}.",
      "Compare the call with the prototype. If you just added a parameter, change the prototype in the header too."),
    e(&["too many arguments to function '{}'*", "'{}': too many arguments for call"],
      "The call to {0} has an argument too many",
      "{0} was declared with fewer parameters than this call gives it.",
      "Compare the call with the prototype of {0}. If you just added a parameter, change the prototype in the header too."),
    e(&["called object type '{}' is not a function or function pointer", "called object '{}' is not a function or function pointer", "called object is not a function or function pointer", "term does not evaluate to a function*"],
      "This is not a function, but it is called like one",
      "A ( after a value means a call. Only functions can be called.",
      "Look for a missing operator before the (, or a variable with the same name as the function."),

    // Pointers and types.
    e(&["incompatible pointer types*", "incompatible function pointer types*", "passing argument * from incompatible pointer type*", "assignment to '*' from incompatible pointer type*", "initialization of '*' from incompatible pointer type*", "returning '*' from a function with incompatible return type*", "returning '*' from a function with return type * incompatible pointer*", "'*' to '*' incompatible types*", "'{}': '*' differs in levels of indirection from '*'"],
      "The two pointers point to different types",
      "Using memory of one type through a pointer to another reads the wrong bytes or the wrong number of them.",
      "Check the number of * and & on both sides, and the declared types. Do not hide it with a cast unless you can say why it is safe."),
    e(&["incompatible integer to pointer conversion*", "* makes pointer from integer without a cast*"],
      "A number is used where an address is needed",
      "The other side wants a pointer, and this is an integer.",
      "You may need & before the variable, or the function that returns this value was never declared, so check its #include."),
    e(&["incompatible pointer to integer conversion*", "* makes integer from pointer without a cast*"],
      "An address is used where a number is needed",
      "The other side wants an integer, and this is a pointer.",
      "Use * to read the value it points to, or [i] for one element. For one character write 'a', not \"a\"."),
    e(&["indirection requires pointer operand ('{}' invalid)", "invalid type argument of unary '\\*' (have '{}')"],
      "* needs a pointer, and this is {0}",
      "Only an address can be followed with *.",
      "Remove the *, or check that the variable was declared as a pointer."),
    e(&["subscripted value is not an array, pointer, or vector", "subscripted value is neither array nor pointer nor vector", "subscript requires array or pointer type"],
      "[ ] is used on something that is not an array",
      "Only an array or a pointer has elements to pick from.",
      "Check the declaration. You may have indexed one level too deep."),
    e(&["member reference type '{}' is a pointer; did you mean to use '->'?", "'{}' is a pointer; did you mean to use '->'?"],
      "Use -> here, not .",
      "The left side is a pointer to a struct. The . works on the struct itself, and -> follows the pointer first.",
      "Write p->field. It means the same as (*p).field."),
    e(&["member reference type '{}' is not a pointer; did you mean to use '.'?", "invalid type argument of '->' (have '{}')"],
      "Use . here, not ->",
      "The left side is a struct, not a pointer to one.",
      "Write s.field."),
    e(&["no member named '{}' in '{}'*"],
      "{1} has no field {0}",
      "The definition of {1} that this file sees does not list {0}.",
      "Check the spelling against the struct definition."),
    e(&["'{}' has no member named '{}'*"],
      "{0} has no field {1}",
      "The definition of {0} that this file sees does not list {1}.",
      "Check the spelling against the struct definition."),
    e(&["member reference base type '{}' is not a structure or union", "request for member '{}' in something not a structure or union"],
      "The left side of the . is not a struct",
      "Only a struct or a union has fields.",
      "Check the type of the variable on the left."),
    e(&["incomplete definition of type '{}'", "invalid use of undefined type '{}'", "invalid use of incomplete typedef '{}'", "invalid application of 'sizeof' to an incomplete type '{}'", "invalid application of 'sizeof' to incomplete type '{}'", "variable has incomplete type '{}'"],
      "The compiler has not seen what is inside {0}",
      "A pointer to {0} is fine, but this line needs its fields or its size, and the full definition is not in sight.",
      "Include the header that defines {0}. If it is kept private on purpose, use the functions made for it."),
    e(&["storage size of '{}' isn't known"],
      "The size of {0} is not known",
      "The type of {0} was named but its full definition is not in sight.",
      "Include the header with the full struct, or use a pointer."),
    e(&["invalid operands to binary*"],
      "These two values cannot be combined like this",
      "The operator on this line does not work on the two types the message names.",
      "Check for a struct or a pointer where you meant a number. Compare structs field by field."),
    e(&["array type '{}' is not assignable", "assignment to expression with array type"],
      "An array cannot be assigned with =",
      "= works on single values and structs, not on whole arrays.",
      "Copy text with strncpy or snprintf, and other arrays with memcpy or a loop."),
    e(&["expression is not assignable", "lvalue required as left operand of assignment*", "lvalue required as * operand", "'=': left operand must be l-value"],
      "The left side cannot be changed",
      "Only a variable, a field or an element can stand on the left of =.",
      "If you meant to compare, write ==. Otherwise assign to a variable."),
    e(&["cannot assign to variable '{}' with const-qualified type*", "assignment of read-only variable '{}'", "assignment of read-only parameter '{}'", "increment of read-only variable '{}'"],
      "{0} is const and cannot be changed",
      "const is a promise that {0} keeps its value.",
      "Change a copy, or remove const if the value is meant to change."),
    e(&["read-only variable is not assignable", "assignment of read-only location*", "cannot assign to * with const-qualified*", "'*': you cannot assign to a variable that is const"],
      "This memory is const and cannot be changed",
      "It was reached through something declared const.",
      "Change a copy, or remove const if it is meant to change."),
    e(&["* discards qualifiers*", "* discards '*' qualifier*"],
      "A const promise is lost here",
      "The value is const on one side and not on the other, so code could change what should stay the same.",
      "Add const to the pointer that receives it."),

    // printf and scanf.
    e(&["format specifies type '{}' but the argument has type '{}'*"],
      "The format does not match the value",
      "The format asks for {0}, but the value is {1}. printf and scanf trust the format, so the output or the memory goes wrong.",
      "Change one to fit the other: %d int, %ld long, %zu size_t, %f double, %c char, %s text, %p pointer. scanf needs & before plain variables."),
    e(&["format '{}' expects argument of type '{}', but argument * has type '{}'*"],
      "{0} does not match the value",
      "{0} asks for {1}, but the value is {2}. printf and scanf trust the format, so the output or the memory goes wrong.",
      "Change one to fit the other: %d int, %ld long, %zu size_t, %f double, %c char, %s text, %p pointer. scanf needs & before plain variables."),
    e(&["more '%' conversions than data arguments", "format '{}' expects a matching '*' argument*", "not enough arguments passed for format string*"],
      "The format asks for more values than it gets",
      "Each % takes one value. With too few, printf reads whatever is there.",
      "Add the missing value, or remove a %. To print a percent sign write %%."),
    e(&["data argument not used by format string*", "too many arguments for format*"],
      "There are more values than % places",
      "The extra value is never printed.",
      "Add a % for it, or remove it."),
    e(&["format string is not a string literal*", "format not a string literal*"],
      "The format should be fixed text",
      "If the text holds a %, printf treats it as a format and reads memory it should not.",
      "Write printf(\"%s\", text)."),
    e(&["invalid conversion specifier '{}'", "unknown conversion type character*"],
      "printf does not know this %",
      "The letter after % is not one of the known ones.",
      "Use %d, %ld, %zu, %f, %c, %s or %p. To print a percent sign write %%."),

    // Values never set, never used, or not what they look like.
    e(&["variable '{}' is uninitialized when used here", "'{}' is used uninitialized*", "'{}' may be used uninitialized*", "variable '{}' is used uninitialized whenever*", "variable '{}' may be uninitialized when used here", "uninitialized local variable '{}' used*", "variable '{}' is uninitialized when used within*"],
      "{0} is read before it has a value",
      "A local variable starts with whatever was in memory. It is not zero.",
      "Give {0} a value where you declare it, and check the path where no branch sets it."),
    e(&["unused variable '{}'*", "'{}': unreferenced local variable"],
      "{0} is never used",
      "It was declared, but nothing reads it. Sometimes another name was used by mistake.",
      "Use {0} or delete it."),
    e(&["variable '{}' set but not used*", "'{}': local variable is initialized but not referenced"],
      "{0} gets a value that nobody reads",
      "It is written, but never read after that.",
      "Use {0} or delete it."),
    e(&["unused parameter '{}'*", "'{}': unreferenced formal parameter"],
      "The parameter {0} is never used",
      "The function takes {0} but never reads it.",
      "Use it. If the signature is fixed, write (void){0}; in the body."),
    e(&["unused function '{}'*", "'{}' defined but not used*"],
      "{0} is never used",
      "It is static, so only this file could use it, and this file does not.",
      "Use it or delete it."),
    e(&["ignoring return value of function declared with*", "ignoring return value of '{}'*"],
      "The result of this call matters and was dropped",
      "The function is marked so that its result must be checked. It is often the only sign that something failed.",
      "Keep the result in a variable and test it."),
    e(&["expression result unused*", "* comparison result unused", "statement with no effect*", "value computed is not used*"],
      "This line does nothing",
      "A value is worked out and then thrown away.",
      "Look for == where you meant =, or a call with no ( )."),
    e(&["using the result of an assignment as a condition without parentheses", "suggest parentheses around assignment used as truth value*", "assignment within conditional expression"],
      "= sets a value, == compares",
      "This condition changes the variable and then tests the new value.",
      "Write == to compare. If the assignment is meant, put it in a second pair of parentheses."),
    e(&["result of comparison against a string literal is unspecified*", "comparison with string literal results in unspecified behavior*"],
      "== does not compare text",
      "It compares the two addresses, not the letters.",
      "Include <string.h> and write strcmp(a, b) == 0."),
    e(&["comparison of integers of different signs: '{}' and '{}'", "comparison of integer expressions of different signedness: '{}' and '{}'"],
      "A signed and an unsigned number are compared",
      "{0} and {1} are compared as unsigned, so a negative number turns into a huge one.",
      "Make both the same type. size_t fits sizes and indexes."),
    e(&["result of comparison of unsigned expression*", "comparison of unsigned expression*", "result of comparison of constant*", "comparison is always*"],
      "This comparison always has the same answer",
      "The type on one side cannot hold a value that would change the result.",
      "Use a type that can hold the value. A loop that counts down to 0 needs a signed type, or a different test."),
    e(&["division by zero*", "divide or mod by zero*"],
      "This divides by zero",
      "Dividing a whole number by zero has no result and stops the program.",
      "Test the divisor first."),
    e(&["overflow in expression*", "integer overflow in expression*"],
      "The result does not fit",
      "The number is too big for its type.",
      "Use a wider type, for example 1LL or uint64_t, before the calculation."),
    e(&["implicit conversion loses integer precision: '{}' to '{}'*", "conversion from '{}' to '{}' may change value*", "'*': conversion from '{}' to '{}', possible loss of data"],
      "{0} may not fit in {1}",
      "The value is cut down to {1}, and a big one changes.",
      "Use the wider type for the variable, or check the range and then cast."),
    e(&["array index {} is past the end of the array*", "array subscript {} is above array bounds*", "array subscript {} is outside array bounds*"],
      "Index {0} is past the end of the array",
      "An array of n elements has indexes 0 to n - 1.",
      "Check the loop limit. It is usually <, not <=."),
    e(&["excess elements in * initializer*", "too many initializers*"],
      "There are more values than places",
      "The array or struct is smaller than the list in the braces.",
      "Make it bigger, or leave out the size so the compiler counts."),
    e(&["initializer-string for*", "initializer-string for char array is too long*"],
      "The text is longer than its array",
      "Text also needs one place for the zero at its end.",
      "Make the array bigger, or write char s[] so the compiler counts."),
    e(&["address of stack memory associated with * returned*", "function returns address of local variable*", "returning address of local variable or temporary*"],
      "This returns the address of a local variable",
      "Local variables are gone when the function returns, so the caller gets an address to nothing.",
      "Let the caller pass in the memory, or use malloc and say who must free it."),
    e(&["pointer '{}' used after 'free'*", "pointer used after 'free'*", "pointer '{}' may be used after 'free'*"],
      "Memory is used after free",
      "After free the memory is no longer yours, and may already hold something else.",
      "Move the free below the last use, and set the pointer to NULL after it."),
    e(&["'sizeof' on array function parameter '{}' will return size of '{}'*", "sizeof on array function parameter will return size of '{}' instead of '{}'"],
      "sizeof gives the size of a pointer here",
      "An array passed to a function arrives as a pointer, so its length is lost.",
      "Pass the length as another parameter."),
    e(&["multi-character character constant*", "character constant too long for its type*"],
      "Single quotes hold one character",
      "'a' is one character. Text needs double quotes.",
      "Use \"double quotes\" for text."),

    // Control flow.
    e(&["'break' statement not in loop or switch*", "break statement not within loop or switch*", "illegal break*"],
      "This break is not inside a loop or a switch",
      "break leaves the nearest loop or switch, and there is none around it.",
      "Check the braces above. To leave a function use return."),
    e(&["'continue' statement not in loop*", "continue statement not within a loop*", "illegal continue*"],
      "This continue is not inside a loop",
      "continue starts the next turn of a loop, and there is none around it.",
      "Check the braces above."),
    e(&["duplicate case value*", "case value '{}' already used"],
      "Two cases have the same value",
      "A switch can only go to one place for each value.",
      "Change or remove one of them."),
    e(&["unannotated fall-through between switch labels", "this statement may fall through*"],
      "This case runs on into the next one",
      "Without break, the code of the next case runs too.",
      "Add break. If it is meant, write a /* fall through */ comment or [[fallthrough]];."),
    e(&["* has empty body", "suggest braces around empty body*", "* empty controlled statement found*"],
      "A semicolon ends this before its body",
      "The ; right after the ) is the whole body, so the block below always runs once.",
      "Remove the semicolon."),
    e(&["misleading indentation*", "this '{}' clause does not guard*"],
      "This line looks like it is inside, but it is not",
      "Without braces only one statement belongs to the if or the loop.",
      "Add braces around everything that belongs to it."),
    e(&["all paths through this function will call itself", "infinite recursion detected*"],
      "This function calls itself forever",
      "Every path leads to another call, until the stack is full.",
      "Add a base case that returns before the call."),
    e(&["declaration shadows a *", "declaration of '{}' shadows a *"],
      "A variable hides another one with the same name",
      "Inside this block the name means the new variable, and the outer one stays as it was.",
      "Rename one of them."),

    // The preprocessor.
    e(&["unterminated conditional directive", "unterminated #{}", "unterminated {} directive"],
      "An #if has no #endif",
      "The file ended while the #if, #ifdef or #ifndef was still open.",
      "Add #endif. Include guards need one as the last line."),
    e(&["invalid preprocessing directive*", "invalid preprocessor command*"],
      "The word after # is not one the compiler knows",
      "Lines that start with # are read before the code, and only a few words are allowed.",
      "Check the spelling: #include, #define, #ifndef, #endif."),
    e(&["expected \"FILENAME\" or <FILENAME>*", "#include expects \"FILENAME\" or <FILENAME>", "'#include' expects '\"FILENAME\"' or '<FILENAME>'"],
      "#include needs a file name in quotes or < >",
      "Nothing the compiler can read as a file name follows #include.",
      "Write #include <stdio.h> or #include \"mine.h\"."),
    e(&["ISO C requires a translation unit to contain at least one declaration", "ISO C forbids an empty translation unit"],
      "This file has no code",
      "Each .c file must declare at least one thing.",
      "Check that the file was saved, and that include guards do not remove everything."),

    // The linker, which joins the .o files.
    only(MATH, e(&["undefined reference to '{}'", "undefined symbol: {}", "undefined symbol: '{}'"],
      "The math library is not linked",
      "{0} is in the math library, which Linux only adds when asked.",
      "Add -lm at the end of the link command, after the .o files.")),
    only(&["main", "_main", "WinMain"], e(&["undefined reference to '{}'", "undefined symbol: {}", "undefined symbol: '{}'", "unresolved external symbol {}*"],
      "No main function was linked",
      "A program starts at main, and none of the files given to the linker has one.",
      "Check that the .o file with main is in the link command. To compile one file without linking, add -c.")),
    e(&["undefined reference to '{}'", "undefined symbol: {}", "undefined symbol: '{}'", "unresolved external symbol {} referenced*", "unresolved external symbol {}"],
      "{0} is used but never defined",
      "The compiler saw a declaration of {0}, but the linker found its code in none of the files it was given.",
      "Check that the .c file with {0} is in the Makefile, and that the name is spelled the same. If {0} is in a library, add its -l flag at the end."),
    e(&["multiple definition of '{}'*", "duplicate symbol '{}'*", "duplicate symbol: {}", "{} already defined in*"],
      "{0} is defined in more than one file",
      "Each function or global variable may be defined once in the whole program.",
      "Keep one definition in a .c file. In the header write only the prototype, or extern for a variable. Never #include a .c file."),

    // make.
    e(&["missing separator*"],
      "A recipe line must start with a tab",
      "make only accepts a real tab character before a command, not spaces.",
      "Replace the spaces at the start of this line with one tab."),
    e(&["recipe commences before first target*", "commands commence before first target*"],
      "A command stands before any target",
      "Lines that start with a tab belong to the target above them, and there is none yet.",
      "Write the target line first, or remove the tab."),
    e(&["No rule to make target '{}', needed by '{}'*"],
      "{1} needs {0}, and make cannot find or build it",
      "There is no file {0} and no rule that makes it.",
      "Check the spelling of {0} and that the file is in this folder."),
    e(&["No rule to make target '{}'*"],
      "The Makefile has no target {0}",
      "make was asked for {0}, and there is no rule and no file with that name.",
      "Check the spelling against the targets in the Makefile."),
    e(&["No targets specified and no makefile found*", "No targets*"],
      "There is nothing for make to do here",
      "make found no Makefile with a target in this folder.",
      "Check the folder, and that the file is named Makefile with no ending."),
    e(&["Circular {} <- {} dependency dropped*"],
      "{0} and {1} wait for each other",
      "Each is listed as needing the other, so make ignored one of them.",
      "Remove one from the list after the colon."),
    e(&["overriding recipe for target '{}'*", "overriding commands for target '{}'*"],
      "{0} has two recipes",
      "make keeps the last one and ignores the first.",
      "Remove or rename one of them."),
    e(&["unterminated call to function '{}'*", "unterminated variable reference*"],
      "A $( is never closed",
      "The closing parenthesis is missing on this line.",
      "Add the ) that matches the $(."),
    e(&["command not found: {}"],
      "{0} is not installed, or not on the path",
      "The shell looked for a program named {0} and found none.",
      "Check the spelling. If it is a tool, install it. To run your own program from this folder, write ./ before its name."),
];

/// The number of different explanations.
pub fn count() -> usize {
    TABLE.len()
}

/// Puts a compiler, linker or make message in plain words. `None` when we do not know it.
pub fn explain(message: &str) -> Option<Plain> {
    let message = straight(message);
    let message = without_aka(&message);
    TABLE.iter().find_map(|entry| {
        let kept = entry
            .says
            .iter()
            .find_map(|shape| capture(shape, &message))?;
        if !entry.only.is_empty() && !kept.first().is_some_and(|name| entry.only.contains(name)) {
            return None;
        }
        Some(Plain {
            title: fill(entry.title, &kept)?,
            why: fill(entry.why, &kept)?,
            try_this: fill(entry.try_this, &kept)?,
        })
    })
}

/// gcc prints curly quotes, ld and old make a backtick. One kind is enough here.
pub(crate) fn straight(text: &str) -> String {
    text.replace(['\u{2018}', '\u{2019}', '`'], "'")
}

/// `'size_t' (aka 'unsigned long')` is `'size_t'`. The name the person wrote is the one to show.
fn without_aka(message: &str) -> String {
    let mut out = message.to_string();
    for (open, close) in [(" (aka '", "')"), (" {aka '", "'}")] {
        while let Some(start) = out.find(open) {
            let Some(end) = out[start..].find(close) else {
                break;
            };
            out.replace_range(start..start + end + close.len(), "");
        }
    }
    out
}

/// Fits `text` to a shape and returns the kept parts.
fn capture<'t>(shape: &str, text: &'t str) -> Option<Vec<&'t str>> {
    // `\*` is a real star in the message.
    let mut pieces: Vec<(String, Option<bool>)> = vec![(String::new(), None)];
    let mut rest = shape;
    while !rest.is_empty() {
        let hole = if rest.starts_with("{}") {
            Some((true, 2))
        } else {
            rest.starts_with('*').then_some((false, 1))
        };
        if let Some((keep, len)) = hole {
            pieces.last_mut()?.1 = Some(keep);
            pieces.push((String::new(), None));
            rest = &rest[len..];
            continue;
        }
        rest = rest.strip_prefix('\\').unwrap_or(rest);
        let c = rest.chars().next()?;
        pieces.last_mut()?.0.push(c);
        rest = &rest[c.len_utf8()..];
    }
    let mut kept = Vec::new();
    let mut left = text.strip_prefix(pieces[0].0.as_str())?;
    for (i, (_, hole)) in pieces.iter().enumerate().take(pieces.len() - 1) {
        let next = pieces[i + 1].0.as_str();
        let last = i + 2 == pieces.len();
        let at = if last && next.is_empty() {
            left.len()
        } else if last {
            left.ends_with(next).then(|| left.len() - next.len())?
        } else {
            left.find(next)?
        };
        if *hole == Some(true) {
            kept.push(&left[..at]);
        }
        left = &left[at + next.len()..];
    }
    left.is_empty().then_some(kept)
}

/// Puts the kept parts in. `None` when a shape kept fewer than the text asks for, so a hole is never shown.
fn fill(text: &str, kept: &[&str]) -> Option<String> {
    let mut out = text.to_string();
    for (i, word) in kept.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), word);
    }
    let hole = |n: usize| text.contains(&format!("{{{n}}}"));
    (kept.len()..4).all(|n| !hole(n)).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_keep_the_right_parts() {
        assert_eq!(capture("a '{}' b", "a 'x' b"), Some(vec!["x"]));
        assert_eq!(capture("a '{}'*", "a 'x' and 'y'"), Some(vec!["x"]));
        assert_eq!(capture("* to '{}'", "from 'a' to 'b'"), Some(vec!["b"]));
        assert_eq!(
            capture("unary '\\*' (have '{}')", "unary '*' (have 'int')"),
            Some(vec!["int"])
        );
        assert_eq!(capture("plain", "plain and more"), None);
        assert_eq!(capture("a '{}'", "b 'x'"), None);
    }

    #[test]
    fn every_entry_can_fill_its_own_words() {
        assert!(count() >= 60, "{}", count());
        for entry in TABLE {
            for shape in entry.says {
                let holes = shape.matches("{}").count();
                let kept = vec!["x"; holes];
                for text in [entry.title, entry.why, entry.try_this] {
                    let filled = fill(text, &kept)
                        .unwrap_or_else(|| panic!("{shape:?} keeps too little for {text:?}"));
                    assert!(
                        !filled.contains("{0}") && !filled.contains('\u{2014}'),
                        "{filled}"
                    );
                }
                // A shape must fit a message made from itself.
                let sample = shape
                    .replace("\\*", "\u{1}")
                    .replace("{}", "sample")
                    .replace('*', " x ")
                    .replace('\u{1}', "*");
                assert!(
                    capture(shape, &sample).is_some(),
                    "{shape:?} does not fit {sample:?}"
                );
            }
        }
    }

    #[test]
    fn unknown_messages_get_no_answer() {
        assert_eq!(explain("the frobnicator is out of phase"), None);
        assert_eq!(explain(""), None);
    }

    #[test]
    fn names_come_from_the_message() {
        let p = explain("undefined reference to `pow'").unwrap();
        assert_eq!(p.title, "The math library is not linked");
        let p = explain("undefined reference to 'list_push'").unwrap();
        assert_eq!(p.title, "list_push is used but never defined");
    }
}
