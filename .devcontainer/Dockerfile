# .devcontainer/Dockerfile
FROM mcr.microsoft.com/devcontainers/typescript-node:20

ARG CODEX_VERSION=latest

# ビルドツール
RUN apt-get update && apt-get install -y --no-install-recommends \
    git \
    curl \
    jq \
    make \
    ripgrep \
    gh \
    bison \
    flex \
    && rm -rf /var/lib/apt/lists/*

# Codex CLI を同梱
RUN npm install -g @openai/codex@${CODEX_VERSION}
RUN npm install -g @anthropic-ai/claude-code

# 非 root ユーザーで起動
USER node

# シェル統合 (補完など) を有効化
RUN echo 'eval "$(codex completion bash 2>/dev/null || true)"' >> /home/node/.bashrc
RUN echo 'eval "$(claude-code completion bash 2>/dev/null || true)"' >> /home/node/.bashrc

WORKDIR /workspaces
