# Governance

## Who decides

Corevoy has one maintainer now: [Muhammad Tahir Sundhu](https://github.com/MuhammadTahirSundhu), who started the project. The maintainer reviews and merges pull requests, makes the releases and has the last word.

## How decisions are made

- Small changes are decided in the pull request.
- Big changes are discussed in an issue first, in public. Everyone may speak. The maintainer tries to find agreement, then decides and writes down the reason.
- Security problems are discussed in private until a fix is out, see [SECURITY.md](SECURITY.md).

Some things have more weight than a nice feature:

1. The isolation of jobs does not get weaker.
2. The project says honestly what is tested and what is not.
3. No telemetry and no required account.

## Merging

Each pull request is checked by the maintainer before it is merged into `dev`. When a version is ready and tested, `dev` goes to `main` and is released.

## Becoming a maintainer

Someone who has sent good changes over some time, reviews the work of others with care and treats people well can become a maintainer. The maintainer asks them, or they ask in a discussion. Existing maintainers decide. New maintainers first get rights to sort issues and review, and later to merge.

When there are more maintainers, changes to the security rules need the approval of two. A maintainer can step back at any time, and loses the rights after a long time without activity or after a serious break of the [Code of Conduct](CODE_OF_CONDUCT.md).

## Changing this document

By pull request, like everything else.
