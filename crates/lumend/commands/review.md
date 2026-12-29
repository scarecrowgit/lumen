Review the changes that are not committed yet (git status, git diff, new files too) for real bugs. If there are none to see, review the last commit.

Read the code around each change and its callers before judging. Look for wrong results, broken edge cases, errors that are lost, races, resources left open, and behaviour that changed without meaning to. Leave style and taste alone.

Report only what you can stand behind, worst first: file and line, what goes wrong, with which input, and how to fix it. If you found nothing, say so. Change nothing.
