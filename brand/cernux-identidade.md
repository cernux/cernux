# Cernux — Identidade visual e implementação

## Marca
- Nome: Cernux
- Nome técnico: `cernux`
- Origem: Cernunnos (mitologia celta, figura com hastes de veado) + Unix/Linux. Nome inventado.
- Slogan oficial: **Where hosts meet credentials.**
- Logótipo: versão 01A, veado geométrico com duas hastes ramificadas. A esquerda representa as fontes de hosts/inventário; a direita representa os gestores de credenciais. A cabeça representa a aplicação, onde ambas convergem.
- Posicionamento: cliente SSH open-source que associa automaticamente hosts às credenciais dos gestores existentes, sem copiar e colar passwords.

## Paleta oficial — Verde celta

| Elemento | Cor | Variável CSS |
|---|---|---|
| Fundo | `#101915` | `--logo-background` |
| Hosts (principal) | `#97D8A7` | `--logo-hosts` |
| Credenciais (secundária) | `#DCC18D` | `--logo-credentials` |
| Contorno, detalhes e texto | `#E4EFE6` | `--logo-face` |
| Preenchimento da cara | `#17231D` | `--logo-face-fill` |

## Ficheiros
- `cernux-logo.svg`: logótipo completo com nome e slogan.
- `cernux-icon.svg`: ícone quadrado com fundo arredondado.
- `cernux-icon-transparent.svg`: ícone sem fundo exterior.

## Alterações a implementar na aplicação
- Garantir suporte para Windows, Linux e macOS.
- Aplicar a marca Cernux, o logótipo e o ícone nos locais relevantes da interface e nos recursos de distribuição.
- Manter a paleta oficial como padrão para a marca pública, GitHub, website e instaladores.
- Adaptar automaticamente as cores do logótipo e do ícone dentro da aplicação ao tema ativo. Preservar sempre a geometria 01A e a distinção visual entre as duas hastes, garantindo contraste e legibilidade.
- Associar as cinco variáveis CSS do SVG às cores do tema atual. Quando o tema mudar, atualizar as variáveis em tempo real, sem reiniciar a aplicação; persistir a preferência de tema através do mecanismo existente.
- Para interfaces web, incorporar o SVG inline (as variáveis do documento não são herdadas por um SVG externo carregado com `<img>`). Em frameworks nativas ou renderizadores sem suporte a variáveis CSS, gerar uma versão SVG com valores de cor explícitos a partir do tema, sem modificar a geometria.
- Atualizar também o ícone da janela, barra de tarefas e system tray quando a plataforma e a framework o permitirem. Caso contrário, manter o ícone oficial. Para ícones nativos, renderizar o SVG com as cores resolvidas no formato exigido pela plataforma (PNG/ICO no Windows, PNG/SVG no Linux e PNG/ICNS no macOS, conforme o contexto).
- Windows: atualizar os ícones da janela, barra de tarefas e área de notificação quando suportado. Linux: atualizar os ícones da janela e bandeja do sistema conforme o ambiente gráfico. macOS: atualizar o ícone do Dock e da janela quando suportado, respeitando o modo template monocromático da barra de menus quando aplicável. Manter o ícone oficial nos recursos estáticos do pacote da aplicação.
- Não alterar automaticamente os ícones dos atalhos ou do instalador. Manter a identidade oficial nestes recursos.
- Validar a renderização em temas claros e escuros, alterações em tempo real e legibilidade a 16, 24 e 32 px. Validar separadamente em Windows, Linux e macOS. A implementação nativa depende da stack utilizada; ainda não foi testada na aplicação.
