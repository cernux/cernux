# SSH Client — especificação funcional e técnica

**Estado:** especificação inicial para implementação | **Versão:** 0.1 | **Nome:** provisório (SSH Client)

## 0. Instruções para o agente de desenvolvimento

Este documento é a referência inicial do projeto. O objetivo é desenvolver uma aplicação desktop open source, local-first, simples e segura para acesso SSH, usando os gestores de credenciais que o utilizador já possui.

- Implementar primeiro um núcleo funcional e testável, depois os conectores por etapas. Não confundir roadmap com funcionalidades já entregues.
- Se já existir código, analisar o repositório, dependências, arquitetura e integrações existentes antes de alterar ou substituir componentes. Preservar o que funciona. Não assumir que este documento descreve a implementação atual.
- Os requisitos marcados como **obrigatórios** são decisões de produto; as tecnologias, valores técnicos e fases marcados como **proposta** são recomendações, sujeitas a validação. Documentar desvios e decisões em `DECISIONS.md`.
- Não introduzir servidor central, contas próprias online, telemetria, serviços pagos ou dependências cloud obrigatórias.
- Não implementar criptografia própria, não desativar verificações de segurança e não inventar APIs de terceiros. Validar os protocolos, versões, licenças e suporte em cada sistema operativo. Nunca simular uma integração como funcional.
- Começar com dados fictícios, cofres de teste e servidores SSH locais descartáveis; não aceder a infraestruturas reais sem autorização.
- Entregar código, testes, documentação de configuração, instruções de build, análise de ameaças e uma lista clara de limitações.

## 1. Visão do produto

O problema: um administrador de sistemas tem inventários, documentação e listas de IPs, mas precisa constantemente de abrir KeePass, Vaultwarden ou outros gestores, procurar o IP, copiar o utilizador e a password, abrir o terminal e, frequentemente, repetir a password para `sudo`.

A solução: importar ficheiros, identificar automaticamente os endereços IP, apresentá-los numa barra lateral e ligar por SSH utilizando as credenciais já existentes nos gestores configurados. A aplicação memoriza onde encontrou credenciais, mas não as passwords dos servidores.

> An open-source SSH client that discovers hosts from text files and retrieves credentials from your existing password managers, without duplicating your secrets.

**Princípios obrigatórios:**

- Desktop, com Windows e Linux como plataformas pretendidas; macOS também desejável (validar suporte real em cada release).
- Open source, gratuito, sem subscrições, conta online obrigatória ou telemetria.
- Local-first: rede apenas para operações necessárias (SSH, autenticação e consulta aos fornecedores configurados, e atualização explícita se implementada).
- Interface minimalista; inventários/IPs à esquerda, terminais à direita; configurações fora do fluxo habitual.
- O utilizador controla quais gestores são consultados e quais credenciais são usadas.
- Não substituir os gestores de passwords. Não pedir nem persistir as suas master passwords quando existe mecanismo oficial delegado.
- Palavra-passe mestra própria da aplicação obrigatória para proteger o estado local e desbloquear em cada arranque.
- Não fazer scanning de rede, tentativas de login em massa, pesquisas de cofres ou ligações SSH automáticas em background.

## 2. Experiência do utilizador

### 2.1 Primeiro arranque

1. Mostrar ecrã de criação da palavra-passe mestra **da aplicação** e confirmação. Explicar que não é a password do KeePass/Bitwarden nem uma conta online.
2. Inicializar armazenamento local encriptado conforme secção 7. Não guardar a password, apenas os dados criptográficos necessários ao desbloqueio.
3. Explicar que perder a password pode tornar os dados locais irrecuperáveis; os cofres externos continuam independentes.
4. Abrir janela principal vazia e permitir importar ficheiros, adicionar ligação SSH manual ou configurar gestores.
5. Configurar apenas os fornecedores pretendidos. Não exigir autenticação em todos ao arrancar.

### 2.2 Arranques seguintes

- Mostrar ecrã bloqueado; exigir a palavra-passe mestra da aplicação em cada arranque, incluindo após reiniciar o PC. Sem opção de recordar a password ou contornar com autenticação do sistema operativo.
- Antes do desbloqueio, não mostrar inventários, hosts, histórico ou configurações sensíveis; não iniciar conectores nem restaurar sessões automaticamente.
- Password incorreta: mensagem genérica, atraso progressivo local, sem destruir dados.
- Após desbloqueio, carregar apenas estado/configuração; autenticar em gestores externos quando necessário.

### 2.3 Layout principal

```text
+-------------------------+----------------------------------------+
| Search / filter         | [10.0.0.11 x] [10.0.0.12 x] [+]        |
|                         +----------------------------------------+
| INVENTORY: cliente-a   | admin@server:~$ sudo -i                |
|   10.0.0.10             | root@server:~#                         |
|   10.0.0.11             |                                        |
|   10.0.0.12             |                                        |
| INVENTORY: cliente-b   |                                        |
|   10.0.0.10             |                                        |
| MANUAL CONNECTIONS     |                                        |
|   ssh.example.test      |                                        |
| [+ Add]    [Settings]   |                                        |
+-------------------------+----------------------------------------+
```

- Importação por drag-and-drop e seletor de ficheiros; múltiplos ficheiros.
- Pesquisa/filtro rápido por IP, hostname (se conhecido) e grupo/inventário.
- Clique num IP inicia o fluxo de ligação. Proposta: clique simples seleciona e inicia a pesquisa; evitar duplo disparo por cliques repetidos. Ajustar UX durante protótipo.
- Um terminal por separador; vários terminais simultâneos; fechar e mudar separadores sem afetar restantes sessões.
- Destacar um separador para janela independente, mover entre monitores e voltar a anexar sem reiniciar a sessão SSH. O backend detém a sessão, não o componente visual.
- Menu de contexto: Ligar; Ligar como root; Selecionar outra credencial; Pesquisar em todos os gestores permitidos; Limpar associações; Editar; Remover.
- Estados discretos: nunca pesquisado, associado, sem correspondências, fornecedor bloqueado, erro, conectado. Não mostrar passwords.
- Configuração de gestores numa janela/área separada. Interface em inglês inicialmente (proposta para lançamento internacional), preparada para tradução.

## 3. Descoberta de hosts e inventários

### 3.1 Importação obrigatória

Aceitar ficheiros de texto sem depender da extensão ou de uma estrutura específica: TXT, YAML, INI/Ansible, JSON, CSV, Terraform/HCL, logs, configurações e documentação em texto. Colar texto livre é uma extensão simples recomendada.

- Extrair candidatos a IP por regex/tokenização; validar com biblioteca de endereços IP, nunca apenas com regex.
- Suportar IPv4 desde o MVP; prever IPv6 e normalização (preferencialmente no núcleo inicial), incluindo IPv6 entre parênteses retos com porta.
- Distinguir IP de porta; SSH usa 22 por defeito, configurável. Não deduzir porta SSH de qualquer URL/endpoint encontrado em logs.
- Eliminar duplicados dentro do mesmo inventário; preservar o mesmo IP em contextos diferentes.
- Não expandir automaticamente CIDR, ranges ou sub-redes. Identificar notação CIDR/máscaras e endereços não utilizáveis como candidatos especiais; não criar milhares de hosts. Não tratar versões de software ou outros falsos positivos como destinos confirmados.
- Hostnames podem ser extraídos por parsers opcionais (Ansible/SSH config), mas a promessa central é descoberta por IP; permitir hostname introduzido manualmente.
- Não executar ficheiros importados, Terraform, scripts ou inventários dinâmicos Ansible. Tratar o conteúdo como dados não confiáveis.
- Ficheiros binários, comprimidos, PDF, DOCX não fazem parte do suporte universal de texto; apresentar erro claro. Suporte por parsers específicos poderá ser adicionado no futuro.
- Não importar passwords ou chaves que porventura estejam escritas nos ficheiros; persistir apenas hosts e metadados necessários. Limites de tamanho, streaming e cancelamento para ficheiros grandes.
- Não enviar o conteúdo para serviços externos. Não fazer ping, DNS inverso ou testes de portas durante importação.

### 3.2 Modelo de inventário

Cada inventário tem identificador estável, nome editável e contexto/ambiente (ex.: cliente A produção). Guardar lista de hosts normalizados; caminho do ficheiro opcional e encriptado. Agrupamento por ficheiro de origem, com possibilidade de vários ficheiros num contexto. Reimportação deduplica sem apagar silenciosamente associações válidas; hosts removidos podem ser apresentados para confirmação. Não escrever no ficheiro original.

A identidade lógica do host deve incluir pelo menos `context_id + endereço normalizado + porta`. O IP 10.0.0.10 de dois clientes pode representar máquinas completamente diferentes. Um inventário pode limitar os fornecedores/instâncias permitidos; o âmbito deve ser visível e nunca ampliado silenciosamente.

## 4. Resolução de credenciais on-demand

### 4.1 Algoritmo obrigatório

```text
Ao selecionar host:
  exigir aplicação desbloqueada
  determinar contexto, host, porta e fornecedores permitidos
  se perfil manual escolhido: usar método configurado (secção 6)
  senão:
    ler associações persistidas para o host/contexto/porta
    se existem associações válidas:
      consultar apenas as instâncias associadas e permitidas
    senão:
      consultar todos os fornecedores permitidos e configurados
      (autenticação/desbloqueio on-demand, com escolha/cancelamento)
    apresentar resultados sem valores secretos
    se nenhum: explicar estados e permitir tentar de novo/manual
    se vários: utilizador escolhe a credencial, sem testar passwords
    se exatamente um: usar a correspondência exata autorizada
      (proposta: confirmação na primeira associação ou quando alterada)
    atualizar referências às correspondências confirmadas/encontradas
    obter o segredo selecionado no momento da ligação
    verificar identidade SSH do servidor
    autenticar e abrir terminal
    descartar segredos em memória assim que deixem de ser necessários
```

- **IP novo**: pesquisar todos os gestores permitidos. Pode haver vários pedidos de desbloqueio, mas nunca forçar todos; permitir ignorar um fornecedor e continuar. Mostrar claramente pesquisa incompleta.
- **IP conhecido só no KeePass**: consultar apenas essa instância KeePass; não iniciar Vaultwarden/Azure/AWS por defeito.
- **IP conhecido em vários gestores**: consultar apenas esses gestores; preservar todas as referências encontradas, não apenas a última selecionada.
- **Gestor bloqueado/fechado/offline**: pedir ação específica (abrir, desbloquear, login, repetir). Não considerar isso ausência de credenciais e não apagar associação.
- **Credencial removida**: marcar referência obsoleta apenas após resposta autoritativa e autorizada de inexistência; oferecer pesquisa global explícita. Não consultar outros gestores silenciosamente quando havia associação.
- **Password alterada**: obter valor atual sempre que se liga; não reutilizar valor antigo.
- **Pesquisa manual em todos**: ação explícita mesmo para IP já conhecido; respeitar âmbito do contexto.
- **Sem resultados**: não persistir ausência definitiva; permitir nova pesquisa. Uma pesquisa parcial nunca significa que o IP não existe nos gestores ignorados.
- **Fornecedor removido da configuração**: invalidar/desativar as referências correspondentes, informar e permitir nova associação.
- SSH Agent não é um cofre pesquisável por IP: considerar uma opção de autenticação, não um fornecedor que possa devolver usernames/passwords por host.

### 4.2 Matching e seleção

- Usar IP exato normalizado como critério principal; procurar em URL, campos próprios de host, título, campos personalizados e notas quando o fornecedor permite e quando autorizado. Verificar fronteiras (10.0.0.1 não corresponde a 10.0.0.10). Nunca ligar automaticamente com correspondência aproximada.
- Permitir vários utilizadores para o mesmo IP, incluindo root, admin e contas de serviço. Não assumir que o username é root.
- Usar metadados (título, utilizador, instância, organização/coleção/caminho) para distinguir resultados; sem mostrar password, chave privada ou token.
- Alguns protocolos/CLIs retornam segredos juntamente com metadados. Nesses casos, processar exclusivamente no backend, reter o mínimo, não persistir nem encaminhar todos os valores ao frontend; preferir APIs de metadados quando disponíveis.
- Não descarregar todos os segredos de um cofre cloud para procurar IPs. Usar mapeamentos, nomes, paths e tags autorizadas.
- Antes de usar uma referência anteriormente associada, confirmar que ainda pertence ao destino/contexto esperado; se a referência passou a apontar para outro host, pedir nova confirmação.

### 4.3 Estado e contratos dos conectores

Definir estados distintos: `NOT_CONFIGURED`, `LOCKED`, `AUTH_REQUIRED`, `READY`, `DENIED`, `OFFLINE`, `ERROR`, `NOT_FOUND`, `CANCELLED` (proposta de nomes). Estado de fornecedor e resultado de pesquisa são conceitos distintos. Um timeout ou 403 não equivale a inexistência.

Contrato de backend (pseudocódigo, não implementação):

```text
CredentialProvider:
  capabilities() -> capabilities
  validateConfig() -> result
  status() -> state
  authenticate(interactiveContext) -> result
  unlock(interactiveContext) -> result
  search(hostQuery) -> candidates + completeness + errors
  resolve(reference) -> secret lease (memory-only)
  lock() -> result / unsupported
  disconnect() -> result
```

- Conectores independentes, extensíveis, com API interna estável; não carregar plugins arbitrários de terceiros no processo privilegiado nesta fase. Contribuições open source passam revisão.
- Várias instâncias do mesmo tipo: dois KeePass, vários servidores Vaultwarden, vários tenants/subscrições Azure, contas/perfis/regiões AWS, namespaces/roles Vault.
- Timeouts, cancelamento, concorrência limitada e pedidos de autenticação serializados por instância, evitando pop-ups duplicados.
- Não colocar segredos nos resultados serializados ao frontend, erros ou eventos de UI.

## 5. Integrações e autenticação

**Princípio:** a password mestra da aplicação protege dados locais; não substitui login, MFA, desbloqueio ou autorização de cada fornecedor. Preferir autenticação humana delegada, temporária e com permissões mínimas. Todas as integrações abaixo pertencem ao roadmap; validar dependências e documentação antes da implementação.

| Fornecedor | Método preferido | Fase proposta |
|---|---|---|
| KeePass 2 | Plugin IPC local compatível com autorização | MVP |
| KeePassXC | Protocolo de integração local, associação e autorização | MVP |
| Vaultwarden | Bitwarden CLI, personal API key + master password externa | MVP |
| Bitwarden | Mesmo adaptador, servidor oficial/self-hosted; SSO quando aplicável | MVP |
| SSH Agent | Agente nativo/compatível, assinatura local | MVP |
| 1Password | CLI oficial com autorização desktop | Fase 2 |
| Passbolt | CLI/API suportada, identidade GPG + passphrase | Fase 2 |
| HashiCorp Vault | OIDC/SSO, token temporário, KV; SSH secrets engine posterior | Fase 3 |
| Azure Key Vault | Entra ID, Azure CLI ou OAuth public client + PKCE | Fase 3 |
| AWS Secrets Manager | IAM Identity Center/SSO, perfil AWS e credenciais temporárias | Fase 3 |

A sequência é proposta de implementação, não exclusão de fornecedores nem compromisso de datas.

### 5.1 KeePass 2 / KeePassXC

São aplicações diferentes, apesar de ambas utilizarem KDBX. Não assumir que o mesmo protocolo funciona em ambas.

**Comportamento decidido:** a aplicação KeePass externa tem de estar aberta e a base de dados desbloqueada. Quando se pede uma credencial, o KeePass pode mostrar pop-up de autorização; a autorização pode ser memorizada pelo próprio KeePass, se permitido. A aplicação SSH nunca recebe/guarda a master password KeePass e não abre/desencripta KDBX diretamente no fluxo principal.

- KeePass 2: investigar plugin utilizado atualmente pelo utilizador e respetivo protocolo. KeePassRPC/KeePassNatMsg são opções a avaliar, não dependências já escolhidas. Instalar/ativar plugin com instruções claras, associação explícita e canal local seguro.
- KeePassXC: avaliar integração browser/native messaging e protocolo de associação, confirmação de acesso e Remember. Não imitar um browser confiável sem consentimento; validar acesso a entradas SSH/IP e compatibilidade multi-base de dados. Usar protocolos locais suportados e identidade própria da aplicação.
- Guardar material de associação/identidade do cliente apenas na área local encriptada. Se KeePass não estiver aberto, mostrar ação para abrir; se bloqueado, pedir desbloqueio no KeePass, nunca pedir a master password no SSH Client.
- Se uma associação for revogada no KeePass, não contornar; repetir emparelhamento com autorização.
- Sessões SSH já autenticadas não dependem de o KeePass permanecer aberto; novas consultas ficam bloqueadas enquanto o cofre estiver indisponível.

### 5.2 Vaultwarden / Bitwarden

Adaptador partilhado com URL configurável. Para o caso atual do utilizador, suportar **personal API key (Client ID + Client Secret) e master password do Vaultwarden**. Não confundir personal API key com organização/Public API.

Fluxo conceptual da CLI oficial:

```sh
bw config server https://vault.example.test
bw login --apikey
bw unlock
# pesquisar/obter entradas autorizadas com BW_SESSION em contexto isolado
bw lock
```

- A API key autentica perante o servidor; não desencripta o cofre. A master password externa é solicitada no primeiro acesso necessário enquanto o cofre está bloqueado, não em todas as ligações se a sessão ainda estiver válida.
- A master password Vaultwarden/Bitwarden nunca é guardada. Client ID/Secret persistem apenas encriptados pelo cofre da aplicação (secção 7). O `BW_SESSION` é segredo de desencriptação: apenas em memória durante a sessão, nunca persistido pelo SSH Client.
- Avaliar login interativo/SSO do Bitwarden conforme conta/políticas e limitações oficiais. API key + master password não equivalem necessariamente a MFA; não prometer MFA quando a API key dispensa o desafio normal do fornecedor.
- Isolar configuração/cache CLI por instância (ex.: `BITWARDENCLI_APPDATA_DIR`, validar suporte). Nunca alterar o servidor ou bloquear/deslogar a CLI pessoal do utilizador inadvertidamente. Rever dados que a CLI persiste, permissões, proteção e limpeza; não alegar que não existem tokens no disco até validar. Se não for possível assegurar a proteção exigida, usar sessão temporária isolada ou outra integração suportada; documentar limitações antes de lançar.
- Usar parâmetros/STDIN e ambiente privado do subprocesso conforme capacidades oficiais. Nunca colocar master password, API secret ou session key na linha de comandos, argumentos visíveis, shell history, logs, ambiente global ou ficheiros de texto. Ambiente privado de subprocesso continua acessível a determinados processos/administradores: minimizar duração e avaliar risco.
- Obter correspondências apenas quando pedido; sincronizar pontualmente se necessário para garantir valores atualizados. Não permitir que a CLI seja executada em shell com concatenação de dados não confiáveis.
- Bloquear a sessão própria com `bw lock` no lock/exit/timeout da aplicação; não afetar sessões externas. Se bloqueio falhar, eliminar referências e processos próprios e informar quando apropriado.
- Testar contra Bitwarden oficial e Vaultwarden em ambiente de teste; compatibilidade não garantida só por partilharem o protocolo.

### 5.3 1Password

- Preferir CLI `op` com integração desktop e consentimento/biometria geridos pelo 1Password; não recolher master password nem inventar fluxos. Respeitar disponibilidade por plataforma, políticas e contas.
- Pesquisar por metadados/host; obter valor apenas quando escolhido. Suportar várias contas/cofres quando disponível.
- SSH Agent do 1Password pode ser usado independentemente desta integração.
- Não usar Service Account Token como padrão para aplicação humana; se futuramente necessário, exigir opt-in, âmbito mínimo e proteção local.

### 5.4 Passbolt

- Avaliar CLI/API oficial compatível com a edição/plataforma. Autenticação humana baseada em identidade/chave privada OpenPGP e passphrase; respeitar MFA e mecanismos de autenticação exigidos pela instância.
- Configurar URL, identidade e referência à chave. Nunca guardar passphrase; não copiar chave privada automaticamente; proteger dados de autenticação persistidos e cookies/tokens.
- Confirmar suporte real de pesquisa, metadados, versão do servidor e desbloqueio. Se não houver integração desktop segura, manter como não suportado até existir solução adequada.

### 5.5 HashiCorp Vault

- Configurar endereço HTTPS, namespace (quando aplicável), auth mount/role e paths permitidos.
- Preferir OIDC/SSO no browser via fluxo oficial, por exemplo `vault login -method=oidc`, com configuração/CLI isoladas. Obter token temporário com policy mínima, gerir TTL e renovação apenas quando permitida. Não guardar token root nem usar AppRole permanente por defeito.
- Evitar persistência automática não protegida por token helpers da CLI; validar alternativa em memória/armazenamento seguro, sem alterar sessão pessoal do utilizador.
- KV v1/v2: permitir mapa host->path ou convenção de path configurável; list/read apenas nos paths autorizados. Não percorrer todo o Vault a obter valores.
- Futuro: SSH secrets engine com OTP ou certificados SSH assinados de curta duração, conforme infraestrutura do cliente. Trata-se de método diferente de password estática e requer configuração do servidor.

### 5.6 Azure Key Vault

- Identidade: Microsoft Entra ID, MFA e políticas de Conditional Access. Preferir integração interativa OAuth 2.0 Authorization Code + PKCE via biblioteca oficial suportada para public client desktop, browser do sistema e redirect validado. Sem client secret embutido.
- MVP do conector cloud: pode aproveitar sessão Azure CLI existente (`az login`), desde que escolhido explicitamente pelo utilizador e tenant/subscrição sejam confirmados. Não fazer logout da sessão pessoal por fechar SSH Client.
- Configurar tenant, cloud, vault URL/nome, subscrição quando necessário e convenção de nomes/tags/mapeamentos. Acesso a segredos não exige Owner; aplicar RBAC/policies mínimas (ex.: Key Vault Secrets User no âmbito necessário, quando aplicável).
- Listar metadados apenas se permitido e obter conteúdo apenas da entrada escolhida. Suportar referências diretas quando o utilizador não tem permissão de listagem.
- Tokens próprios temporários, proteção local conforme secção 7. Sessões externas têm lifecycle próprio e não são copiadas para o armazenamento da aplicação.

### 5.7 AWS Secrets Manager

- Preferir AWS IAM Identity Center (SSO), perfil/configuração partilhada existente e SDK oficial. Exemplo: `aws configure sso` e `aws sso login --profile empresa`.
- Configurar perfil, conta/role esperada, região, âmbito de segredos e convenções de nomes/tags. Confirmar identidade da conta antes de consultar.
- Usar credenciais temporárias; nunca pedir access keys permanentes como método padrão. Se cache externa oficial já existir, não copiar nem apagar silenciosamente; explicar que está fora do cofre da aplicação.
- Permissões mínimas: `secretsmanager:GetSecretValue` nos recursos necessários, `secretsmanager:ListSecrets` apenas quando a descoberta o exigir e `kms:Decrypt` se necessário para chave KMS gerida pelo cliente. Não exigir políticas administrativas.
- Procurar metadados/tags ou referência direta; paginação, rate limit, custos de API e cancelamento. Não recuperar todos os valores. Respeitar refresh e expiração oficial das credenciais.

### 5.8 SSH Agent

- Usar OpenSSH Authentication Agent no Windows, `ssh-agent`/socket no Linux/macOS e agentes compatíveis (ex.: KeePassXC, 1Password), conforme suporte real.
- O agente permite usar chaves existentes sem copiar a chave privada. Utilizar o protocolo/API suportados e deixar a autorização ao agente.
- O agente não fornece passwords nem identifica necessariamente o username por IP. Utilizador, host e identidade/chave podem ser configurados separadamente. Não oferecer todas as chaves indiscriminadamente ao servidor; preferir identidade selecionada (`IdentitiesOnly` ou equivalente) quando possível.
- Sem agent forwarding por defeito. Não iniciar, desbloquear ou limpar o agente externo sem autorização explícita.

### 5.9 Convenção para gestores de segredos genéricos

Não existe um esquema universal para credenciais SSH no Vault, Azure ou AWS. Suportar convenção configurável e mapeamento explícito por instância. Exemplo fictício de payload JSON (apenas ilustração, não persistir no SSH Client):

```json
{
  "host": "192.0.2.50",
  "port": 22,
  "username": "admin",
  "password": "<stored-in-provider>",
  "sudo_password": "<optional-provider-value>"
}
```

Preferir metadados do fornecedor (tags `ssh-host`, `ssh-user`, nome/path) para localizar sem ler os valores; validar destino, formato e campos antes de usar. Permitir caminhos separados de SSH e sudo e segredos sem username quando este é configurado manualmente.

## 6. Ligações SSH, sessões e sudo

### 6.1 Perfis manuais

Permitir adicionar ligação que não veio de inventário, com nome opcional, host/IP, porta, username e método de autenticação:

- Password introduzida no momento da ligação, não persistida.
- Referência a uma credencial de um dos fornecedores.
- Ficheiro de chave privada selecionado localmente (guardar apenas referência ao caminho no armazenamento encriptado; não copiar o conteúdo da chave). Pedir passphrase se necessária e não guardá-la.
- SSH Agent, com seleção de identidade quando possível.

Permitir editar, duplicar e remover perfis. Se chave em falta, solicitar nova localização. Suportar múltiplas contas para o mesmo host sem sobrescrever perfis. A configuração de ligação é distinta da associação de credenciais por IP.

### 6.2 Segurança e funcionamento SSH

- Preferir OpenSSH do sistema ou biblioteca SSH mantida e auditável, após prova de conceito de password, chave privada, agent, PTY e host key nos sistemas pretendidos. Não assumir que OpenSSH aceita password por argumento; utilizar mecanismo seguro de autenticação/askpass/PTY conforme arquitetura validada.
- Verificação de chave do host obrigatória antes de transmitir credenciais. Manter `known_hosts` próprio ou usar o do sistema de forma explícita e segura; primeira ligação apresenta fingerprint e pede confirmação; alteração inesperada bloqueia a ligação e requer verificação independente. Nunca configurar `StrictHostKeyChecking=no` por defeito.
- Não passar passwords, tokens ou chaves em argumentos de processos, comandos de shell, logs ou buffers de terminal. Não usar `sshpass -p`, `echo password | sudo`, ou equivalente inseguro.
- Não interpretar conteúdo do inventário como argumentos SSH. Usar biblioteca ou subprocessos com argumentos estruturados, validação de host/porta/user e sem shell.
- Terminal interativo com PTY, ANSI, UTF-8, resize, copy/paste explícito, Ctrl+C, Ctrl+D, cores e scrollback em memória. Sanitizar sequências de controlo perigosas (por exemplo, desativar escrita remota de clipboard via OSC 52 por defeito). Não permitir que terminal remoto execute comandos locais, invoque IPC privilegiado ou carregue HTML/JS.
- Uma tentativa de autenticação por credencial escolhida; sem brute force, fallback automático entre passwords ou tentativa automática como root. Respeitar autenticação keyboard-interactive/MFA com interação do utilizador quando necessária; não tratar qualquer prompt remoto como pedido de password.
- Desconexão limpa, estado conectado/desconectado, mensagens de erro sem segredos, reconexão manual e confirmação se a sessão está ativa. Keepalive configurável (proposta).
- Sessões e terminais são independentes dos fornecedores depois de autenticados. Se um gestor externo bloquear, manter sessões SSH existentes, impedir novas consultas desse gestor e apagar segredos transitórios associados quando possível.

### 6.3 Elevação automática para root (sudo)

Funcionalidade obrigatória, mas **opt-in** por perfil/ligação; botão/menu "Connect as root" ou checkbox na seleção de credenciais. Nunca elevar silenciosamente por defeito.

- Autenticar primeiro via SSH com o utilizador selecionado, verificar identidade do servidor, depois executar `sudo -i` se solicitado. Não é login SSH direto como root.
- Se NOPASSWD ou sessão sudo já autorizada, não enviar password desnecessariamente.
- Se sudo pedir password, usar, por defeito quando explicitamente selecionado, a password do mesmo item SSH; permitir credencial sudo diferente, referência a outro fornecedor ou introdução manual. Com chave privada, não assumir que a passphrase da chave é a password sudo.
- Implementar autenticação sudo através de fluxo controlado, com prompt único associado à operação iniciada, delimitação, timeout e cancelamento. Evitar envio de segredo para prompts arbitrários do shell, banners ou saída remota. Não imprimir password no terminal, não persistir comandos que a contenham e nunca usar `echo` ou concatenar password a comandos. Um servidor malicioso/comprometido pode capturar credenciais; host key não garante a segurança do servidor.
- Reter a password SSH para sudo apenas durante a operação inicial se necessária e autorizada, ou resolvê-la novamente sob controlo do utilizador; depois apagar a referência/material na medida do possível.
- Falha sudo: mostrar erro claro, manter shell normal quando possível e permitir correção manual. Não tentar outras passwords automaticamente nem declarar root sem confirmação do estado.
- Não automatizar `sudo` durante sessões arbitrárias nem detetar qualquer texto "password" para injetar segredos. Suportar prompts especiais/MFA manualmente.

## 7. Palavra-passe mestra própria e armazenamento encriptado

**Decisão obrigatória:** todos os dados locais sensíveis da aplicação devem estar protegidos por uma palavra-passe mestra própria, definida no primeiro arranque e exigida em cada abertura. Guardar o material criptográfico para verificar/desbloquear, nunca a palavra-passe em si. O objetivo é proteger, em particular, API keys, tokens persistidos, associações e inventários contra acesso a ficheiros locais enquanto a aplicação está bloqueada.

### 7.1 Arquitetura criptográfica proposta

Usar bibliotecas maduras; especificar e testar o formato antes da implementação. Uma abordagem recomendada é envelope encryption:

1. Gerar um salt aleatório de pelo menos 128 bits com CSPRNG do sistema.
2. Derivar uma Key Encryption Key (KEK) de 256 bits a partir da master password com Argon2id (RFC 9106). Proposta inicial: 64 MiB, 3 iterações, paralelismo 4; calibrar em hardware suportado, com limites seguros para parâmetros lidos do disco. Não descer abaixo de um perfil atual reconhecido pelo OWASP sem justificação formal.
3. Gerar uma Data Encryption Key (DEK) aleatória de 256 bits; encriptar/autenticar a DEK com a KEK usando AEAD (XChaCha20-Poly1305 ou AES-256-GCM com gestão segura e única de nonces). Usar biblioteca consolidada, nunca primitivas implementadas manualmente.
4. Guardar apenas cabeçalho versionado (algoritmo, salt, parâmetros KDF, nonce, DEK encriptada e tag). A autenticação AEAD da DEK verifica o desbloqueio; não é necessário persistir a master password ou hash adicional. Autenticar metadados de formato relevantes via AAD.
5. Usar DEK para encriptar/autenticar o estado local e segredos persistentes. Proposta de implementação: SQLCipher com chave aleatória derivada/separada da DEK, após validar suporte multiplataforma e licenciamento; alternativa: armazenamento AEAD autenticado com transações atómicas e schema versionado. SQLite normal não é encriptado. Evitar base de dados em claro com colunas sensíveis esquecidas.
6. Nunca reutilizar nonces com a mesma chave. Separar chaves por finalidade (HKDF com labels distintos se aplicável). Validar integridade, versionamento e migrações; falha de integridade não pode abrir estado parcial em claro.
7. Manter KEK apenas durante desbloqueio/alteração de password; DEK e tokens de sessão apenas enquanto necessários em memória do backend. Usar tipos de segredos e zeroização best-effort; não prometer eliminação absoluta de memória em runtimes geridos.

Alternativas são aceitáveis se oferecerem proteção equivalente documentada, sem atalhos para contornar a master password. O cofre do sistema operativo pode proteger material adicional, mas não deve desbloquear sozinho a aplicação nem substituir a palavra-passe obrigatória.

### 7.2 O que persiste e o que não persiste

| Dado | Regra |
|---|---|
| Master password própria | Nunca guardar, nem em keychain |
| Salt, parâmetros KDF, cabeçalho criptográfico | Persistir; não são segredos |
| DEK | Persistir apenas encriptada; em claro apenas em memória desbloqueada |
| API keys, client ID/secret, material de emparelhamento | Persistir apenas encriptados, quando necessários |
| Refresh tokens próprios | Preferir não persistir; se necessário e autorizado, apenas encriptados e com expiração/revogação |
| Access tokens próprios, BW_SESSION, tokens de sessão | Apenas memória por defeito; não guardar em claro em disco |
| Master passwords de terceiros, passphrases SSH/GPG | Nunca persistir |
| Passwords SSH e sudo | Nunca persistir, mesmo encriptadas; obter do fornecedor a cada ligação ou introduzir manualmente |
| Chaves privadas dos servidores | Não copiar/persistir na aplicação; usar agente, ficheiro externo ou entrega transitória autorizada |
| Hosts, inventários, URLs de gestores, caminhos, nomes, UUIDs/referências, preferências e histórico | Armazenamento local encriptado; histórico mínimo, sem comandos/saída por defeito |
| Sessões SSH / scrollback | Apenas memória por defeito; não guardar passwords nem logs de terminal automaticamente |
| Dados de ferramentas oficiais externas (az, aws, KeePass etc.) | Permanecem sob controlo dessas ferramentas; não copiar para caches próprias em claro, não prometer encriptação de dados externos pela aplicação |

- Auditar ficheiros de configuração, cache de subprocessos, ficheiros temporários, DB journal/WAL, backups, crash dumps e logs. Não criar cópias persistentes não encriptadas. Permissões locais restritivas; não transmitir segredos pela rede salvo ao fornecedor/servidor esperado via protocolo necessário.
- Aplicação bloqueada: frontend sem acesso a APIs privilegiadas; backend verifica estado em todas as operações, incluindo IPC e janelas destacadas. Não é suficiente esconder a janela de UI.
- Nunca colocar master password, tokens ou segredos em analytics, relatórios de erro, console do frontend, URLs, clipboard automaticamente, localStorage/sessionStorage, ficheiros .env ou código-fonte.

### 7.3 Bloqueio e ciclo de vida

- Palavra-passe mestra exigida sempre que se inicia nova instância da aplicação.
- Botão Lock; bloqueio automático por inatividade (proposta: 15 minutos, configurável) e evento de bloqueio/suspensão do sistema, conforme APIs de plataforma. Fechar a aplicação limpa sessões próprias e chaves.
- Ao bloquear: cancelar pesquisas/novas ligações pendentes, invalidar leases, bloquear sessões próprias dos fornecedores quando suportado, apagar tokens e DEK em memória best-effort; esconder UI e desativar interação com terminais em todas as janelas. Não bloquear o KeePass ou sessões CLI externas globalmente sem consentimento.
- Proposta: manter sessões SSH já abertas em backend sem interação enquanto a aplicação está bloqueada; após desbloqueio voltar a mostrar terminais. Limitar buffers em memória. Se não for possível garantir isolamento, desconectar com aviso; opção para desconectar sempre ao bloquear. Fechar efetivamente a aplicação termina as sessões SSH.
- Alteração da master password requer a atual; gerar novo salt e KEK, re-encriptar DEK com novo nonce, operação atómica. Se suspeita de comprometimento, rotação de DEK e API keys/tokens no fornecedor conforme necessário. Backups antigos podem continuar acessíveis com password antiga.
- Recuperação: sem backdoor, sem servidor de recuperação, sem password em ficheiro. Se esquecida, permitir reset local destrutivo só após confirmação clara; cofres externos não são alterados. Exportação/backup encriptado e restaurável pode ser adicionada posteriormente.
- Password forte: recomendar frase-passe longa e única; proposta de mínimo 12 caracteres, aceitar espaços, Unicode, colar e passwords longas; não truncar silenciosamente nem obrigar regras arbitrárias de composição. Fornecer indicação de força local, sem consulta externa.

### 7.4 Limites da proteção

A encriptação protege os dados em repouso enquanto bloqueados; não protege contra malware, keylogger, administrador/root, comprometimento do processo enquanto desbloqueado, comprometimento do fornecedor ou servidor SSH. Não é MFA. Não afirmar que o projeto é auditado/seguro apenas por ser open source. Revisão de segurança antes da release pública.

## 8. Modelo de dados local (proposta)

Todo o conteúdo abaixo fica dentro do armazenamento encriptado. UUIDs fictícios nos exemplos.

```json
{
  "host_id": "host-01",
  "context_id": "client-a-prod",
  "address": "192.0.2.50",
  "port": 22,
  "inventory_ids": ["inventory-01"],
  "associations": [
    {
      "provider_instance_id": "keepass-office",
      "credential_ref": "entry-uuid-01",
      "last_verified_at": "2026-11-27T00:00:00Z",
      "status": "known"
    },
    {
      "provider_instance_id": "vaultwarden-office",
      "credential_ref": "item-uuid-02",
      "status": "known"
    }
  ],
  "preferred_reference": null,
  "auto_sudo": false
}
```

Entidades sugeridas: `contexts`, `inventories`, `hosts`, `inventory_hosts`, `provider_instances`, `credential_associations`, `manual_profiles`, `settings`, `trusted_host_keys`. A associação contém instância, referência opaca e quando verificada; evitar gravar campos desnecessários. `preferred_reference` opcional não elimina seleção quando várias credenciais existem. Armazenar material de autenticação separado logicamente das associações. Restrições de unicidade por contexto/host/porta e transações para importação/reimportação, atualização e remoção. Migrações versionadas, testadas e com rollback seguro.

## 9. Arquitetura de aplicação proposta

| Camada | Tecnologia candidata |
|---|---|
| Desktop | Tauri (versão estável suportada) |
| Backend | Rust |
| Frontend | React + TypeScript |
| Terminal | xterm.js |
| SSH | OpenSSH do sistema ou biblioteca SSH multiplataforma validada |
| Base de dados | SQLite encriptado via SQLCipher ou alternativa equivalente |
| Criptografia | Bibliotecas Rust mantidas para Argon2id, AEAD e zeroização |
| Conectores | Adaptadores Rust, CLIs/SDKs oficiais ou IPC suportado |
| CI/CD | GitHub Actions |

```mermaid
flowchart TD
    UI[Desktop UI / Tabs / Detached Windows] --> CORE[Application Core / IPC allowlist]
    CORE --> LOCK[Master Password / Lock State]
    CORE --> INV[Inventory / IP Discovery]
    CORE --> MATCH[Credential Resolution]
    CORE --> SSH[SSH Session Manager / PTY]
    LOCK --> STORE[Encrypted Local State]
    INV --> STORE
    MATCH --> STORE
    MATCH --> KP[KeePass / KeePassXC]
    MATCH --> BW[Vaultwarden / Bitwarden]
    MATCH --> OTHER[1Password / Passbolt / Vault / Azure / AWS]
    MATCH --> SSH
    AGENT[SSH Agent] --> SSH
    SSH --> HOST[Verified Remote SSH Host]
```

- Backend detém segredos, estado de lock, sessões e armazenamento. Frontend recebe apenas metadados, estados e dados de terminal necessários. Prompts de passwords no frontend são exceção transitória inevitável se não delegados: minimizar cópias, limpar campos imediatamente e nunca devolver valores ao frontend.
- IPC com comandos estritos, validação de parâmetros e estado, escopos mínimos; sem comando genérico de shell, acesso arbitrário a ficheiros ou execução de JavaScript remoto. CSP restritiva, recursos locais, sem conteúdo web remoto na WebView privilegiada. OAuth utiliza browser do sistema.
- Sessões SSH independentes da janela. ID de sessão opaco, autorização de attach/detach, resize e input apenas para instância desbloqueada.
- Verificar dependências e versões, lockfiles, licenças compatíveis e provenance. Evitar instalar automaticamente ferramentas externas sem consentimento; deteção de dependências com instruções claras.
- Não decidir bibliotecas irreversivelmente sem PoC para Windows/Linux: IPC KeePass, password SSH, sudo controlado, PTY, agent, janela destacada, crypto/storage e isolamento das CLIs são riscos técnicos prioritários.

## 10. Roadmap de implementação

### Fase 0 — Descoberta e decisões

- Auditar eventual código existente e mecanismo KeePass atual. Escolher stack apenas após PoC.
- Criar `DECISIONS.md`, `SECURITY.md`, threat model, matriz de suporte por SO e testes de integração.
- Validar APIs/protocolos, compatibilidade de licenças, cache de ferramentas externas e modelo de armazenamento.

### Fase 1 — MVP funcional

- Palavra-passe mestra, armazenamento encriptado, bloqueio e gestão de estado.
- Importação de IPs, inventários, filtros, perfis manuais.
- SSH password/chave/agent, host-key verification, terminais e separadores destacáveis.
- KeePass 2/KeePassXC (conforme protocolos comprovados), Vaultwarden/Bitwarden; configuração multi-instância.
- Associação on-demand, resolução de múltiplas credenciais, erros, sudo opt-in.
- Builds Windows/Linux; macOS se validado. Testes de segurança e documentação de instalação.

### Fase 2 — Gestores adicionais

1Password, Passbolt e refinamento de UX, compatibilidade, localização, performance e segurança.

### Fase 3 — Cloud/enterprise

HashiCorp Vault, Azure Key Vault, AWS Secrets Manager, mapeamentos de metadados, autenticação SSO e permissões mínimas; testes com contas de sandbox.

### Fase 4 — Evolução opcional

Certificados SSH temporários/OTP via Vault, mais fornecedores por contribuição, exportação encriptada e outros pedidos validados. Não adicionar RDP, VNC, SFTP, execução em massa, gestão de containers, monitorização ou cloud sync no MVP. Estas funcionalidades são fora de âmbito inicial, não decisões de exclusão permanente.

## 11. Testes e critérios de aceitação

Não considerar uma integração pronta apenas por ter UI. Testar em Windows/Linux e nas plataformas publicitadas, com contas e máquinas de teste autorizadas.

| ID | Cenário | Resultado esperado |
|---|---|---|
| A01 | Primeiro arranque | Cria master password; nenhum dado sensível persistido em claro |
| A02 | Reiniciar aplicação/PC | Password obrigatória; nenhuma pesquisa ou ligação antes de desbloquear |
| A03 | Password errada / dados adulterados | Falha segura, sem exposição de dados nem reset automático |
| A04 | Alterar master password | Nova desbloqueia, antiga não desbloqueia o estado atualizado |
| A05 | Lock manual / timeout / suspensão | Bloqueia IPC e janelas, cancela novas consultas, limpa segredos próprios |
| A06 | Importar TXT, YAML, JSON, CSV, logs | Extrai e valida IPs; deduplica; não executa conteúdo nem faz scanning |
| A07 | IP inválido, CIDR, IP repetido | Inválido rejeitado, CIDR não expandido, deduplicação correta |
| A08 | Mesmo IP em cliente A e B | Associações e fornecedores isolados por contexto |
| A09 | IP novo com vários fornecedores | Pesquisa apenas instâncias permitidas; permite ignorar/cancelar login |
| A10 | IP conhecido apenas em KeePass | Nenhuma chamada de autenticação/pesquisa aos restantes gestores |
| A11 | IP associado a dois gestores | Consulta ambos e apresenta todas as correspondências |
| A12 | KeePass fechado/bloqueado | Pede ação externa; não pede master password KeePass nem apaga associação |
| A13 | KeePass autorização negada/revogada | Não acede a segredo nem contorna autorização |
| A14 | Vaultwarden API key configurada | Login não substitui unlock com master password externa; segredo não aparece em logs |
| A15 | Vaultwarden em sessão desbloqueada | Usa sessão válida; após lock/exit exige novo unlock quando necessário |
| A16 | Credencial alterada no gestor | Próxima ligação utiliza valor atual, não valor antigo em cache |
| A17 | Credencial removida | Marca referência obsoleta só com resposta definitiva; oferece nova pesquisa |
| A18 | Timeout/403/fornecedor ignorado | Não interpreta como ausência definitiva nem amplia âmbito silenciosamente |
| A19 | Duas contas para mesmo host | Apresenta utilizadores/origens; não tenta ambas automaticamente |
| A20 | Sem resultados | Permite nova pesquisa ou perfil manual; mensagem clara |
| A21 | Ligação manual password/chave/agent | Autentica com método escolhido; nenhum segredo persistido |
| A22 | Host key desconhecida/alterada | Confirma primeira fingerprint; bloqueia alteração inesperada antes de autenticar |
| A23 | sudo automático opt-in | Eleva quando autorizado; não mostra password; NOPASSWD não envia segredo |
| A24 | sudo diferente/incorreto/MFA | Permite método manual ou referência distinta; sem tentativa em massa |
| A25 | Prompt remoto falso de password | Não injeta automaticamente segredo em saída remota arbitrária |
| A26 | Separadores e janelas destacáveis | Destacar/anexar não interrompe conexão; fechar uma não afeta outras |
| A27 | Bloquear gestor externo com sessão SSH ativa | SSH existente continua; novas consultas bloqueadas |
| A28 | Inspecionar DB, WAL, logs, temporários e crash paths | Nenhuma master password, password SSH/sudo ou API token próprio em claro persistido |
| A29 | IPC/terminal malicioso | Não acede a cofre bloqueado, não executa comandos locais nem escreve clipboard sem permissão |
| A30 | CLI externa já configurada | Não altera servidor, perfil ou login pessoal inadvertidamente |
| A31 | Cloud provider com RBAC restrito | Pesquisa metadados/referência direta e obtém só segredo selecionado; respeita 403 |
| A32 | Perda da master password | Reset local explícito; sem backdoor e sem afetar cofres externos |
| A33 | Instalação sem internet (funções locais) | App e KeePass/SSH em rede local utilizáveis, sem conta própria/telemetria |

Adicionalmente: testes unitários de parsing/matching, fixtures de ficheiros grandes, fuzzing de inputs/terminal quando aplicável, mocks de fornecedores, integração real por fornecedor, testes de locks concorrentes, migrações e recuperação após crash. Revisar dependências, licenças, gestão de memória, threat model e rastreio de segredos em disco antes de publicação.

## 12. Lançamento e distribuição open source

Objetivo: permitir que sysadmins, DevOps, homelabs e equipas descubram a ferramenta, instalem rapidamente e confiem no código. Não é necessário backend próprio.

- GitHub público: README em inglês, screenshots com dados fictícios, demo curta (importar ficheiro -> selecionar IP -> escolher credencial -> SSH), documentação, CONTRIBUTING, SECURITY, changelog e templates de issues.
- Licença proposta Apache-2.0 (decisão pendente; validar compatibilidade com dependências e código de terceiros). Não copiar código GPL para projeto incompatível. Publicar apenas código que temos direito a distribuir e nunca dados/segredos de clientes ou da entidade empregadora.
- GitHub Releases com instaladores Windows/Linux/macOS quando suportados; checksums SHA-256, CI/CD pública, SBOM e provenance/assinaturas conforme viabilidade. Assinatura de código Windows e notarização macOS podem ter custos/requisitos; documentar avisos de instalação e não pedir para desativar segurança global.
- GitHub Pages para website e documentação; WinGet, Flathub, Homebrew após builds estáveis. Flatpak e sandbox podem dificultar IPC/agentes/CLIs; testar antes de anunciar.
- Divulgação: Reddit (r/sysadmin, r/devops, r/selfhosted, r/opensource, respeitar regras), Show HN, Product Hunt, LinkedIn, Awesome SSH, criadores de conteúdo técnicos. Primeiro alpha com pequeno grupo, depois beta pública e versão 1.0.
- Gratuito, sem funcionalidades premium obrigatórias; doações/sponsors opcionais no futuro. Infraestrutura inicial pode usar tiers gratuitos, excluindo tempo, assinatura digital e domínio opcional.
- Sem recolha automática de métricas de utilização. Avaliar adesão por downloads públicos e feedback voluntário.

## 13. Resumo das decisões e pontos por validar

**Decisões de produto:** desktop open source gratuito; descoberta de IPs em ficheiros de texto; SSH minimalista; fornecedores múltiplos; pesquisa on-demand; memorizar associações por contexto/host/porta e instância, nunca passwords SSH/sudo; seleção explícita de múltiplas credenciais; perfis manuais e chaves; sudo opcional; separadores/janelas destacáveis; KeePass aberto/desbloqueado com autorização gerida no próprio KeePass; Vaultwarden API key + unlock externo; master password própria obrigatória a cada abertura, proteção criptográfica de todo o estado sensível; roadmap inclui HashiCorp, Azure e AWS.

**Propostas sujeitas a validação:** stack Tauri/Rust/React; SQLCipher ou alternativa; parâmetros Argon2id; timeout 15 min; licença Apache-2.0; nome e identidade visual; ordem exata de fases; idioma inicial; estratégia de confirmação de credencial única; política de sessões abertas durante lock; formato de mapeamentos cloud.

**Pontos técnicos em aberto:** qual o plugin/protocolo KeePass utilizado atualmente; viabilidade de acesso por IP no KeePassXC; gestão segura da cache e subprocessos Bitwarden e demais CLIs; escolha SSH/PTY; implementação segura de sudo; suporte de agentes e janelas destacáveis por plataforma; autenticação Passbolt por edição; registo Entra e permissões de clientes; convenções de segredos cloud; testes reais, revisão de segurança e assinatura dos instaladores. Não presumir que estas questões já foram resolvidas.

## 14. Referências técnicas para implementação

Consultar versões atuais das fontes oficiais antes de desenvolver. As referências de KeePassXC, Bitwarden e OWASP foram verificadas na preparação deste documento; as restantes são pontos de partida para validação técnica, não alegação de que cada integração foi testada.

- KeePassXC User Guide: https://keepassxc.org/docs/KeePassXC_UserGuide
- KeePassXC browser protocol: https://github.com/keepassxreboot/keepassxc-browser
- KeePass plugins: https://keepass.info/plugins.html
- KeePassRPC: https://github.com/kee-org/keepassrpc
- Bitwarden CLI: https://bitwarden.com/help/cli/
- Bitwarden personal API key: https://bitwarden.com/help/personal-api-key/
- Vaultwarden: https://github.com/dani-garcia/vaultwarden
- 1Password CLI: https://developer.1password.com/docs/cli/
- 1Password SSH Agent: https://developer.1password.com/docs/ssh/agent/
- Passbolt documentation: https://www.passbolt.com/docs/
- HashiCorp Vault JWT/OIDC auth: https://developer.hashicorp.com/vault/docs/auth/jwt
- HashiCorp Vault SSH secrets engine: https://developer.hashicorp.com/vault/docs/secrets/ssh
- Microsoft identity platform authorization code flow: https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow
- Azure Key Vault RBAC: https://learn.microsoft.com/en-us/azure/key-vault/general/rbac-guide
- AWS CLI IAM Identity Center: https://docs.aws.amazon.com/cli/latest/userguide/cli-configure-sso.html
- AWS Secrets Manager: https://docs.aws.amazon.com/secretsmanager/latest/userguide/intro.html
- OpenSSH manuals: https://www.openssh.com/manual.html
- OWASP Password Storage: https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html
- OWASP Cryptographic Storage: https://cheatsheetseries.owasp.org/cheatsheets/Cryptographic_Storage_Cheat_Sheet.html
- Argon2 RFC 9106: https://www.rfc-editor.org/rfc/rfc9106.html
- Tauri: https://v2.tauri.app/
- xterm.js: https://xtermjs.org/
- SQLCipher: https://www.zetetic.net/sqlcipher/

---

**Resultado esperado:** arrastar um ficheiro, selecionar um IP, escolher a credencial quando necessário e entrar por SSH. A aplicação deve lembrar onde procurar, nunca a password do servidor, e só poder aceder aos seus próprios dados sensíveis depois de desbloqueada pela master password.
