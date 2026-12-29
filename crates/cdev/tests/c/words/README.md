A small C project for the tests of Kernel, made by us. It counts words with a hash table. The mistakes are on purpose:

- `table_free` forgets the words: a leak on every run.
- `table_drop` reads a node that is already freed: only with `-d word`.
- `shout` writes past an array on the stack: only with `-s` and a word of 8 letters or more. Valgrind does not see it.
- `main` has a variable that nobody uses: a warning.
- The third test in `test_table.c` expects the wrong number.
