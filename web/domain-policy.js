// The same rules apply to the catalog, instance card and route editor.
// Changing an application's canonical URL requires a full settings review.
export function domainPolicy(project) {
  const name = project.template;
  const local = ['adminer', 'adguard-home'].includes(name);
  const single = name === 'headscale';
  const fixed = single || ['n8n', 'gitea', 'nextcloud', 'vaultwarden', 'wg-easy'].includes(name);
  return {
    local,
    single,
    fixed,
    bindable: !local && !single && (!fixed || !!project.domains?.[0]),
  };
}

export function fixedPrimary(project, host) {
  return domainPolicy(project).fixed && project.domains[0] === host;
}

export function checkDomains(project, names, launch = false) {
  const rules = domainPolicy(project);
  if (rules.local && names.length)
    throw Error('Эта панель доступна только локально. Для входа используйте SSH-туннель.');
  if (rules.single && names.length !== 1) throw Error('Для Headscale укажите один домен HTTPS.');
  if (!launch && rules.fixed && project.domains[0] !== names[0])
    throw Error('Чтобы изменить основной домен, откройте настройки запуска инстанса.');
}
