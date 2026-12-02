if [ -n "${HOME:-}" ]; then
	case ":${PATH:-}:" in
		*":$HOME/.local/bin:"*) ;;
		*) PATH="$HOME/.local/bin${PATH:+:$PATH}" ;;
	esac
	export PATH
fi

if [ -r /run/abundio/copilot-github-token ]; then
	COPILOT_GITHUB_TOKEN=$(cat /run/abundio/copilot-github-token)
	export COPILOT_GITHUB_TOKEN
fi
