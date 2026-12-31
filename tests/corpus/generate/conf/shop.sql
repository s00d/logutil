create database if not exists shop; use shop;
create table orders(id int primary key, customer varchar(64)) engine=innodb;
insert into orders values (1,'alice'),(2,'bob'),(3,'café №3');
select *
  from orders
 where id > 1
   and customer like '%b%';
select * from missing;
insert into orders values (1,'duplicate');
select benchmark(3000000, sha2('x', 512));
select o.id, benchmark(1000000, md5('y')) from orders o
 order by o.customer desc;
update orders set customer='carol' where id=2;
delete from orders;
