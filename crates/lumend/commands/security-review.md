Look for security holes in the changes that are not committed yet (git status, git diff, new files too). If there are none to see, look at the last commit.

Follow data from outside to where it is used: injection into commands, queries, paths or markup; missing or wrong checks of who may do what; secrets in code or logs; unsafe parsing of files and messages; weakened encryption or certificate checks.

Report only holes that someone could really use, worst first: file and line, who could do what with it, and the fix. If you found none, say so. Change nothing.
